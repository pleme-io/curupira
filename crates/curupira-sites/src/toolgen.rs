//! Compile a [`ConsoleProfile`] into MCP tool definitions.
//!
//! This is the author-time half of the plugin system: a profile goes in, and a
//! self-contained [`Bundle`] comes out carrying every tool's name, description,
//! JSON Schema and the **already-emitted JavaScript** it evaluates. curupira's
//! TypeScript server loads the bundle at startup and spawns nothing — no Rust
//! runs at request time.
//!
//! # Two constraints from the host, both load-bearing
//!
//! **Tools must be registered at startup.** curupira registers every provider
//! statically because the MCP client does not refresh its tool list after the
//! initial connection. So "become aware of the context" cannot mean swapping
//! tools when the tab changes: all sites' tools exist from the start, and which
//! profile is *live* is resolved per call. [`Bundle::site_for_url`] is that
//! resolution.
//!
//! **The registry is one flat map, and a duplicate name silently overwrites.**
//! Not an error — an overwrite. So every generated name is namespaced by the
//! profile id, and [`Bundle::validate`] refuses a bundle with a collision rather
//! than letting one site's tool quietly shadow another's.
//!
//! # Always emit a JSON Schema
//!
//! curupira's `BaseToolProvider.listTools` falls back to
//! `{type:'object', additionalProperties:true}` when a definition has no
//! `jsonSchema`, and only logs it. That fallback is worse than useless: the tool
//! appears to take anything, so a caller's wrong arguments arrive as a runtime
//! failure instead of a schema rejection. Every tool here carries a real schema.

use serde::{Deserialize, Serialize};

use crate::app::{AppProfile, AxOp, AxPerform, View};
use crate::desktop::{DesktopOp, DesktopProfile};
use crate::emit;
use crate::error::{Result, SitesError};
use crate::profile::{ConsoleProfile, Effect, Page, Profile};
use crate::testplan::{CompiledAppTest, CompiledTest};

/// What driving a generated tool does, mirrored from the profile so the TS side
/// can enforce the borrowed-ground gate without re-reading the profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToolKind {
    /// Navigate to a page. Carries the ready probe.
    Goto,
    /// Read data from the current page.
    Read,
    /// Click a control.
    Act,
}

/// One generated MCP tool, fully baked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolSpec {
    /// Globally-unique MCP tool name, namespaced by profile id.
    pub name: String,
    pub description: String,
    pub kind: ToolKind,
    /// Profile-local page this tool belongs to.
    pub page: String,
    /// JSON Schema for the tool's arguments. Never omitted — see the module doc.
    pub json_schema: serde_json::Value,
    #[serde(flatten)]
    pub program: Program,
    /// For `Goto`: the absolute URL template, placeholders unresolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url_template: Option<String>,
    /// For `Goto`: an in-page tab to activate after load.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab: Option<String>,
    /// For `Act`: whether a grant is required before this may be driven.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<Effect>,
    /// For `Act`: what the control does, shown to whoever is asked to grant it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub describes: Option<String>,
    /// For a typing `Act`: `js` focuses the box, the caller's `value` is sent
    /// as trusted input, then this says how to submit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<CompiledInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upload: Option<crate::profile::FileInput>,
    /// For a fetch `Read`: `js` is a function the server calls with an object
    /// of these params, taken from the caller's `params`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetch: Option<CompiledFetch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<crate::window::TimeWindow>,
}

/// A fetch read's call contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompiledFetch {
    /// The fetch path, kept for the reader of a bundle.
    pub path: String,
    /// The `{param}` names the call needs, in order.
    pub params: Vec<String>,
}

/// A typing action's submit step, compiled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "submit", rename_all = "kebab-case")]
pub enum CompiledInput {
    /// Type only; the operator sends.
    None,
    /// Press Enter as a trusted key event.
    Enter,
    /// Evaluate this click.
    Click { js: String },
}

fn compile_input(i: &crate::profile::TextInput) -> Result<CompiledInput> {
    Ok(match &i.submit {
        None => CompiledInput::None,
        Some(crate::profile::Submit::Enter) => CompiledInput::Enter,
        Some(crate::profile::Submit::Click(l)) => CompiledInput::Click { js: emit::emit_click(l)? },
    })
}

/// One page event stream, compiled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompiledEvent {
    pub page: String,
    pub name: String,
    pub install_js: String,
    pub drain_js: String,
}

fn compile_events(p: &ConsoleProfile) -> Result<Vec<CompiledEvent>> {
    let mut out = Vec::new();
    for page in &p.pages {
        for s in &page.events {
            out.push(CompiledEvent {
                page: page.name.clone(),
                name: s.name.clone(),
                install_js: emit::emit_watch_install(s)?,
                drain_js: emit::emit_watch_drain(&s.name)?,
            });
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Program {
    Js { js: String },
    Ax { ax: Box<AxOp> },
    Desktop { desktop: DesktopOp },
}

impl Program {
    #[must_use]
    pub fn js(&self) -> Option<&str> {
        match self {
            Program::Js { js } => Some(js),
            _ => None,
        }
    }

    #[must_use]
    pub fn ax(&self) -> Option<&AxOp> {
        match self {
            Program::Ax { ax } => Some(ax.as_ref()),
            _ => None,
        }
    }

    #[must_use]
    pub fn desktop(&self) -> Option<&DesktopOp> {
        match self {
            Program::Desktop { desktop } => Some(desktop),
            _ => None,
        }
    }
}

/// One console's compiled surface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteBundle {
    pub id: String,
    #[serde(flatten)]
    pub target: SiteTarget,
    pub tools: Vec<ToolSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "target", rename_all = "kebab-case")]
pub enum SiteTarget {
    Browser {
        base_url: String,
        #[serde(rename = "match")]
        match_urls: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tests: Vec<CompiledTest>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        events: Vec<CompiledEvent>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        launch: Option<crate::profile::AppLaunch>,
    },
    MacosApp {
        bundle_id: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tests: Vec<CompiledAppTest>,
    },
    Desktop {
        app: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bundle_id: Option<String>,
        tier: crate::desktop::Tier,
        why: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        promote: Option<String>,
    },
}

impl SiteBundle {
    #[must_use]
    pub fn match_urls(&self) -> &[String] {
        match &self.target {
            SiteTarget::Browser { match_urls, .. } => match_urls,
            SiteTarget::MacosApp { .. } | SiteTarget::Desktop { .. } => &[],
        }
    }

    #[must_use]
    pub fn test_count(&self) -> usize {
        match &self.target {
            SiteTarget::Browser { tests, .. } => tests.len(),
            SiteTarget::MacosApp { tests, .. } => tests.len(),
            SiteTarget::Desktop { .. } => 0,
        }
    }

    #[must_use]
    pub fn claims_url(&self, url: &str) -> bool {
        self.match_urls().iter().any(|m| !m.is_empty() && url.contains(m.as_str()))
    }
}

/// Every compiled console, as the TS server loads it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bundle {
    /// Bumped when the shape changes, so a server reading an older bundle can
    /// say so rather than silently mis-reading fields.
    pub schema_version: u32,
    pub sites: Vec<SiteBundle>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspaces: Vec<Workspace>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub postures: Vec<Posture>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack: Option<StackProvenance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<Budget>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OverBudget {
    Reload,
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Budget {
    pub enabled: bool,
    pub max_tabs: u32,
    pub tab_memory_mb: u32,
    pub chrome_memory_mb: u32,
    pub sample_seconds: u32,
    pub cdp_timeout_ms: u32,
    pub over: OverBudget,
}

impl Budget {
    pub fn check(&self) -> std::result::Result<(), String> {
        if self.max_tabs == 0 {
            return Err("budget.max_tabs must be at least 1".into());
        }
        if self.tab_memory_mb == 0 || self.chrome_memory_mb < self.tab_memory_mb {
            return Err(format!("budget.chrome_memory_mb {} must be at least budget.tab_memory_mb {} (and both above 0)", self.chrome_memory_mb, self.tab_memory_mb));
        }
        if self.sample_seconds < 10 {
            return Err(format!("budget.sample_seconds {} must be at least 10", self.sample_seconds));
        }
        if self.cdp_timeout_ms < 500 {
            return Err(format!("budget.cdp_timeout_ms {} must be at least 500", self.cdp_timeout_ms));
        }
        Ok(())
    }
}

impl Default for Budget {
    fn default() -> Self {
        Budget { enabled: true, max_tabs: 30, tab_memory_mb: 1536, chrome_memory_mb: 8192, sample_seconds: 60, cdp_timeout_ms: 4000, over: OverBudget::Reload }
    }
}

/// A named operating state (e.g. `off`, `warm`, `incident`): which workspaces
/// stay open, when, how sign-ins are refilled, and who is told when a person
/// must sign in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Posture {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub workspaces: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hours: Option<[u8; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub days: Vec<u8>,
    pub interval_minutes: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signin: Vec<FormSignin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconcile: Option<Reconcile>,
}

/// The eventual state a posture holds while curupira runs, converged every
/// `tick_seconds`: the workspace tabs (`enforce` reopens a missing one,
/// `observe` only reports it) and any other tab (`question` asks once,
/// `close` closes it, `ignore` leaves it), except URLs matching `allow`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reconcile {
    pub tick_seconds: u32,
    pub tabs: TabMode,
    pub strays: StrayMode,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TabMode {
    Enforce,
    Observe,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StrayMode {
    Question,
    Close,
    Ignore,
}

/// Refill a username/password form on any tab whose URL contains `match`,
/// reading the values from files so no secret enters the config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormSignin {
    #[serde(rename = "match")]
    pub match_url: String,
    pub user_file: String,
    pub password_file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_selector: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password_selector: Option<String>,
}

/// A named set of tabs brought up together, resolved to absolute URLs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workspace {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub tabs: Vec<WorkspaceTab>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceTab {
    pub key: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
}

/// Which layers built a stacked bundle, and which entries were refused.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackProvenance {
    pub layers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<String>,
}

/// Current bundle schema version.
pub const SCHEMA_VERSION: u32 = 2;

/// How long a generated `goto` waits for its page to become ready.
/// Generous on purpose: a console behind a slow backend is normal, and the
/// waiter reports WHICH signal never held, so a long wait still ends in a
/// diagnosis rather than a bare timeout.
pub const READY_TIMEOUT_MS: u64 = 15_000;
pub const READY_POLL_MS: u64 = 150;

impl Bundle {
    /// Compile a set of profiles.
    pub fn compile(profiles: &[Profile]) -> Result<Self> {
        let mut sites = Vec::with_capacity(profiles.len());
        for p in profiles {
            p.validate()?;
            sites.push(match p {
                Profile::Browser(p) => SiteBundle {
                    id: p.id.clone(),
                    target: SiteTarget::Browser {
                        base_url: p.base_url.clone(),
                        match_urls: p.match_urls.clone(),
                        tests: crate::testplan::compile(p)?,
                        events: compile_events(p)?,
                        launch: p.launch.clone(),
                    },
                    tools: generate(p)?,
                },
                Profile::MacosApp(p) => SiteBundle {
                    id: p.id.clone(),
                    target: SiteTarget::MacosApp {
                        bundle_id: p.bundle_id.clone(),
                        tests: crate::testplan::compile_app(p),
                    },
                    tools: generate_app(p),
                },
                Profile::Desktop(p) => SiteBundle {
                    id: p.id.clone(),
                    target: SiteTarget::Desktop {
                        app: p.app.clone(),
                        bundle_id: p.bundle_id.clone(),
                        tier: p.tier,
                        why: p.why.clone(),
                        promote: p.promote.clone(),
                    },
                    tools: generate_desktop(p),
                },
            });
        }
        let b = Self { schema_version: SCHEMA_VERSION, sites, ..Self::default() };
        b.validate()?;
        Ok(b)
    }

    /// Refuse a bundle whose tool names collide.
    ///
    /// The host registry would accept it and silently keep the last one, so the
    /// only place this can be caught is here.
    pub fn validate(&self) -> Result<()> {
        let mut seen = std::collections::BTreeMap::new();
        for s in &self.sites {
            for t in &s.tools {
                if let Some(prev) = seen.insert(t.name.clone(), s.id.clone()) {
                    return Err(SitesError::Config(format!(
                        "tool name collision: '{}' generated by both site '{prev}' and site \
                         '{}' — the host registry would silently keep only one",
                        t.name, s.id
                    )));
                }
            }
        }
        Ok(())
    }

    /// Which site claims this tab URL, if any.
    ///
    /// Returns the FIRST match in load order and does not attempt to rank
    /// candidates: two profiles claiming one URL is an authoring mistake, and
    /// picking a "best" one would hide it behind plausible behaviour. Callers
    /// that care should surface [`Bundle::sites_for_url`] instead.
    #[must_use]
    pub fn site_for_url(&self, url: &str) -> Option<&SiteBundle> {
        self.sites.iter().find(|s| s.claims_url(url))
    }

    /// Every site claiming this URL — so an ambiguous match is visible rather
    /// than silently resolved.
    #[must_use]
    pub fn sites_for_url(&self, url: &str) -> Vec<&SiteBundle> {
        self.sites
            .iter()
            .filter(|s| s.claims_url(url))
            .collect()
    }
}

/// Generate every tool for one profile.
pub fn generate(profile: &ConsoleProfile) -> Result<Vec<ToolSpec>> {
    let mut out = Vec::new();
    for page in &profile.pages {
        out.push(goto_tool(profile, page)?);
        for r in &page.reads {
            let (description, json_schema, js, fetch) = match r.fetch() {
                Some((path, ptr)) => {
                    let params = path.params();
                    (
                        format!(
                            "Read '{}' on the '{}' page: GET {} on the page's origin with its session, JSON at '{}'",
                            r.name,
                            page.name,
                            path.as_str(),
                            ptr.as_str()
                        ),
                        fetch_schema(&params),
                        emit::emit_fetch(path, ptr, emit::DEFAULT_READ_LIMIT)?,
                        Some(CompiledFetch { path: path.as_str().to_string(), params }),
                    )
                }
                None => (
                    format!("Read '{}' on the '{}' page", r.name, page.name),
                    no_args_schema(),
                    emit::emit_read_checked(r)?,
                    None,
                ),
            };
            out.push(ToolSpec {
                name: tool_name(&profile.id, &page.name, "read", &r.name),
                description,
                kind: ToolKind::Read,
                page: page.name.clone(),
                json_schema,
                program: Program::Js { js },
                url_template: None,
                tab: None,
                effect: None,
                describes: None,
                input: None,
                upload: None,
                fetch,
                window: None,
            });
        }
        for a in &page.actions {
            let mutating = a.effect == Effect::Mutate;
            out.push(ToolSpec {
                name: tool_name(&profile.id, &page.name, "act", &a.name),
                // The description is what a model reads when deciding whether to
                // call this. A mutating control says so first, in words, rather
                // than only in a field the model may not surface.
                description: if mutating {
                    format!(
                        "MUTATES the host: {} (control '{}' on the '{}' page). Requires an \
                         explicit operator grant naming this action.",
                        if a.describes.is_empty() { "changes state" } else { &a.describes },
                        a.name,
                        page.name
                    )
                } else {
                    format!("Click '{}' on the '{}' page (read-only)", a.name, page.name)
                },
                kind: ToolKind::Act,
                page: page.name.clone(),
                json_schema: {
                    let mut s = if mutating { grant_schema() } else { no_args_schema() };
                    if a.input.is_some() {
                        with_value(&mut s, "The text to type");
                    }
                    if a.file.is_some() {
                        with_value(&mut s, "Absolute path of the file to upload, or several separated by newlines; each must be a regular file under the upload root (CURUPIRA_UPLOAD_ROOT, default ~/.local/share/curupira/uploads)");
                    }
                    s
                },
                program: Program::Js {
                    js: if a.input.is_some() {
                        emit::emit_focus(&a.locator)?
                    } else if a.file.is_some() {
                        emit::emit_file_target(&a.locator)?
                    } else {
                        emit::emit_click(&a.locator)?
                    },
                },
                url_template: None,
                tab: None,
                effect: Some(a.effect),
                describes: Some(a.describes.clone()),
                input: a.input.as_ref().map(|i| compile_input(i)).transpose()?,
                upload: a.file.clone(),
                fetch: None,
                window: None,
            });
        }
    }
    Ok(out)
}

fn goto_tool(profile: &ConsoleProfile, page: &Page) -> Result<ToolSpec> {
    let params = route_params(&page.route);
    let mut json_schema = params_schema(&params);
    if let Some(w) = &page.window {
        let knob = w.knob().to_string();
        json_schema["properties"][&knob] = serde_json::json!({ "type": "string", "description": format!("bounded time window back from now, default {}", w.default_span()) });
        let required: Vec<serde_json::Value> = json_schema["required"].as_array().cloned().unwrap_or_default().into_iter().filter(|r| r != &serde_json::json!(knob)).collect();
        json_schema["required"] = serde_json::Value::Array(required);
    }
    Ok(ToolSpec {
        name: tool_name(&profile.id, &page.name, "goto", ""),
        description: format!("Navigate to the '{}' page", page.name),
        kind: ToolKind::Goto,
        page: page.name.clone(),
        json_schema,
        // A waiter, not a probe. Round F1 measured why: a probe nobody acts
        // on let reads run against the previous page's DOM.
        program: Program::Js { js: emit::emit_ready_wait(&page.ready, READY_TIMEOUT_MS, READY_POLL_MS)? },
        url_template: Some(join_url(&profile.base_url, &page.route)),
        tab: page.tab.clone(),
        effect: None,
        describes: None,
        input: None,
        upload: None,
        fetch: None,
        window: page.window.clone(),
    })
}

#[must_use]
pub fn generate_app(profile: &AppProfile) -> Vec<ToolSpec> {
    let mut out = Vec::new();
    for view in &profile.views {
        out.push(app_goto_tool(profile, view));
        for r in &view.reads {
            out.push(ToolSpec {
                name: tool_name(&profile.id, &view.name, "read", &r.name),
                description: format!(
                    "Read '{}' in the '{}' view of {}",
                    r.name, view.name, profile.bundle_id
                ),
                kind: ToolKind::Read,
                page: view.name.clone(),
                json_schema: no_args_schema(),
                program: Program::Ax {
                    ax: Box::new(AxOp::Read { read: r.clone(), limit: emit::DEFAULT_READ_LIMIT }),
                },
                url_template: None,
                tab: None,
                effect: None,
                describes: None,
                input: None,
                upload: None,
                fetch: None,
                window: None,
            });
        }
        for a in &view.actions {
            out.push(app_act_tool(profile, view, a));
        }
    }
    out
}

fn app_act_tool(profile: &AppProfile, view: &View, a: &crate::app::AxAction) -> ToolSpec {
    let mutating = a.effect == Effect::Mutate;
    let verb = match a.perform {
        AxPerform::Press => "Press",
        AxPerform::SetValue => "Set the value of",
    };
    let mut schema = if mutating { grant_schema() } else { no_args_schema() };
    if a.perform == AxPerform::SetValue {
        with_value(&mut schema, "The text to set on the element");
    }
    ToolSpec {
        name: tool_name(&profile.id, &view.name, "act", &a.name),
        description: if mutating {
            format!(
                "MUTATES the host: {} ({} '{}' in the '{}' view of {}). Requires an explicit \
                 operator grant naming this action.",
                if a.describes.is_empty() { "changes state" } else { &a.describes },
                verb.to_lowercase(),
                a.name,
                view.name,
                profile.bundle_id
            )
        } else {
            format!(
                "{verb} '{}' in the '{}' view of {} (read-only)",
                a.name, view.name, profile.bundle_id
            )
        },
        kind: ToolKind::Act,
        page: view.name.clone(),
        json_schema: schema,
        program: Program::Ax { ax: Box::new(AxOp::Act { action: a.clone() }) },
        url_template: None,
        tab: None,
        effect: Some(a.effect),
        describes: Some(a.describes.clone()),
        input: None,
        upload: None,
        fetch: None,
        window: None,
    }
}

fn app_goto_tool(profile: &AppProfile, view: &View) -> ToolSpec {
    ToolSpec {
        name: tool_name(&profile.id, &view.name, "goto", ""),
        description: format!(
            "Bring {} to the front and wait until the '{}' view is ready",
            profile.bundle_id, view.name
        ),
        kind: ToolKind::Goto,
        page: view.name.clone(),
        json_schema: params_schema(&[]),
        program: Program::Ax { ax: Box::new(AxOp::Ready { ready: view.ready.clone() }) },
        url_template: None,
        tab: None,
        effect: None,
        describes: None,
        input: None,
        upload: None,
        fetch: None,
        window: None,
    }
}

#[must_use]
pub fn generate_desktop(profile: &DesktopProfile) -> Vec<ToolSpec> {
    let base = |name: String, description: String, kind: ToolKind, view: &str, schema, op| ToolSpec {
        name,
        description,
        kind,
        page: view.to_string(),
        json_schema: schema,
        program: Program::Desktop { desktop: op },
        url_template: None,
        tab: None,
        effect: None,
        describes: None,
        input: None,
        upload: None,
        fetch: None,
        window: None,
    };
    let mut out = Vec::new();
    for v in &profile.views {
        out.push(base(
            tool_name(&profile.id, &v.name, "goto", ""),
            format!("Plan bringing {} to the '{}' view through computer use", profile.app, v.name),
            ToolKind::Goto,
            &v.name,
            params_schema(&[]),
            DesktopOp::Ready { ready: v.ready.clone() },
        ));
        for r in &v.reads {
            out.push(base(
                tool_name(&profile.id, &v.name, "read", &r.name),
                format!("Plan reading '{}' ({}) in the '{}' view of {}", r.name, r.region, v.name, profile.app),
                ToolKind::Read,
                &v.name,
                no_args_schema(),
                DesktopOp::Read { region: r.region.clone() },
            ));
        }
        for a in &v.actions {
            let mutating = a.effect == Effect::Mutate;
            let mut schema = if mutating { grant_schema() } else { no_args_schema() };
            if !a.params.is_empty() {
                schema["properties"]["params"] = serde_json::json!({
                    "type": "object",
                    "additionalProperties": { "type": "string" },
                    "description": format!("Step parameters: {}", a.params.join(", ")),
                });
                let mut required = schema["required"].as_array().cloned().unwrap_or_default();
                required.push(serde_json::json!("params"));
                schema["required"] = serde_json::Value::Array(required);
            }
            let mut t = base(
                tool_name(&profile.id, &v.name, "act", &a.name),
                if mutating {
                    format!(
                        "MUTATES the host: {} ('{}' in the '{}' view of {}, through computer use). Requires an explicit operator grant naming this action.",
                        if a.describes.is_empty() { "changes state" } else { &a.describes },
                        a.name,
                        v.name,
                        profile.app
                    )
                } else {
                    format!("Plan '{}' in the '{}' view of {} through computer use (read-only)", a.name, v.name, profile.app)
                },
                ToolKind::Act,
                &v.name,
                schema,
                DesktopOp::Act { steps: a.steps.clone(), params: a.params.clone() },
            );
            t.effect = Some(a.effect);
            t.describes = Some(a.describes.clone());
            out.push(t);
        }
    }
    out
}

/// `{site}_{page}_{verb}[_{leaf}]`, sanitized to what an MCP tool name allows.
fn tool_name(site: &str, page: &str, verb: &str, leaf: &str) -> String {
    let mut n = format!("{}_{}_{}", slug(site), slug(page), verb);
    if !leaf.is_empty() {
        n.push('_');
        n.push_str(&slug(leaf));
    }
    n
}

/// Lowercase, and anything outside `[a-z0-9_]` becomes `_`.
///
/// Collapsing runs matters: `delete-cluster` and `delete_cluster` must not both
/// become distinct-looking names that differ only by a character the host may
/// normalize, and `a--b` should not yield `a__b` while `a-b` yields `a_b`.
pub(crate) fn slug(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_us = false;
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            last_us = false;
        } else if !last_us {
            out.push('_');
            last_us = true;
        }
    }
    out.trim_matches('_').to_string()
}

/// `{param}` placeholders in a route, in order, deduplicated.
fn route_params(route: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = route;
    while let Some(i) = rest.find('{') {
        rest = &rest[i + 1..];
        let Some(j) = rest.find('}') else { break };
        let name = &rest[..j];
        if !name.is_empty() && !out.iter().any(|e| e == name) {
            out.push(name.to_string());
        }
        rest = &rest[j + 1..];
    }
    out
}

fn params_schema(params: &[String]) -> serde_json::Value {
    let mut props = serde_json::Map::new();
    for p in params {
        props.insert(
            p.clone(),
            serde_json::json!({ "type": "string", "description": format!("route parameter '{p}'") }),
        );
    }
    serde_json::json!({
        "type": "object",
        "properties": props,
        "required": params,
        "additionalProperties": false,
    })
}

fn with_value(schema: &mut serde_json::Value, description: &str) {
    schema["properties"]["value"] = serde_json::json!({ "type": "string", "description": description });
    let mut required = schema["required"].as_array().cloned().unwrap_or_default();
    required.push(serde_json::json!("value"));
    schema["required"] = serde_json::Value::Array(required);
}

fn fetch_schema(params: &[String]) -> serde_json::Value {
    if params.is_empty() {
        return no_args_schema();
    }
    let mut inner = params_schema(params);
    for p in params {
        inner["properties"][p]["description"] = serde_json::json!(format!("value for '{{{p}}}' in the fetch path, percent-encoded"));
    }
    serde_json::json!({
        "type": "object",
        "properties": { "params": inner },
        "required": ["params"],
        "additionalProperties": false,
    })
}

fn no_args_schema() -> serde_json::Value {
    serde_json::json!({ "type": "object", "properties": {}, "additionalProperties": false })
}

/// A mutating tool takes the operator's grant as a required argument.
///
/// Making it required and free-text is the point: it cannot be defaulted, and
/// what the operator actually said travels with the call into the log rather
/// than being asserted after the fact.
fn grant_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "authorized_by": {
                "type": "string",
                "description": "The operator's explicit go-ahead for THIS action, in their own words. Required: this control mutates the host.",
                "minLength": 1
            }
        },
        "required": ["authorized_by"],
        "additionalProperties": false,
    })
}

fn join_url(base: &str, route: &str) -> String {
    format!("{}/{}", base.trim_end_matches('/'), route.trim_start_matches('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(id: &str) -> ConsoleProfile {
        ConsoleProfile::from_yaml(&format!(
            r#"
id: {id}
base_url: https://platform.example.invalid
match:
  - platform.example.invalid
pages:
  - name: cluster
    route: /clusters/{{cluster_id}}
    ready:
      - !selector-present ".xterm"
    reads:
      - name: pods
        locator: !selector "table.pods"
        kind: !table
    actions:
      - name: refresh
        locator: !button-text "Refresh"
        effect: observe
      - name: delete-cluster
        locator: !button-text "Delete"
        effect: mutate
        describes: permanently destroys the cluster
"#
        ))
        .expect("fixture parses")
    }

    fn chat_profile() -> ConsoleProfile {
        ConsoleProfile::from_yaml(
            r#"{"id":"chat","base_url":"https://chat.example.invalid","match":["chat.example.invalid"],
               "launch":{"app":"/Applications/Chat.app","port":9333},
               "pages":[{"name":"channel","route":"/c/{id}",
                 "actions":[
                   {"name":"send","locator":{"selector":"div[contenteditable]"},"effect":"mutate","describes":"posts a message as the operator","input":{"submit":"enter"}},
                   {"name":"draft","locator":{"selector":"div[contenteditable]"},"effect":"mutate","input":{}}],
                 "events":[{"name":"messages","within":"[role=list]","items":"[role=listitem]","contains":["ALERT"]}]}]}"#,
        )
        .expect("chat fixture parses")
    }

    #[test]
    fn a_typing_action_requires_value_and_grant_and_compiles_its_submit() {
        let t = generate(&chat_profile()).unwrap();
        let send = t.iter().find(|x| x.name == "chat_channel_act_send").unwrap();
        assert_eq!(send.json_schema["required"], serde_json::json!(["authorized_by", "value"]));
        assert_eq!(send.input, Some(CompiledInput::Enter));
        assert!(send.program.js().unwrap().contains("focus()"));
        let draft = t.iter().find(|x| x.name == "chat_channel_act_draft").unwrap();
        assert_eq!(draft.input, Some(CompiledInput::None));
    }

    #[test]
    fn a_fetch_read_compiles_to_a_callable_with_its_params_required() {
        let p = ConsoleProfile::from_yaml(
            r#"{"id":"metrics","base_url":"https://metrics.example.com","match":["metrics.example.com"],
               "pages":[{"name":"home","route":"/",
                 "reads":[
                   {"name":"rules","locator":{"fetch":"/api/v1/rules"},"kind":{"json":"/data/groups"}},
                   {"name":"query","locator":{"fetch":"/api/ds/{uid}/query?query={promql}"},"kind":{"json":"/data/result"}}]}]}"#,
        )
        .unwrap();
        let t = generate(&p).unwrap();
        let rules = t.iter().find(|x| x.name == "metrics_home_read_rules").unwrap();
        assert_eq!(rules.fetch, Some(CompiledFetch { path: "/api/v1/rules".into(), params: vec![] }));
        assert_eq!(rules.json_schema, no_args_schema());
        assert!(rules.program.js().unwrap().starts_with("(async (P) =>"));
        let query = t.iter().find(|x| x.name == "metrics_home_read_query").unwrap();
        assert_eq!(query.fetch.as_ref().unwrap().params, vec!["uid", "promql"]);
        assert_eq!(query.json_schema["required"], serde_json::json!(["params"]));
        assert_eq!(query.json_schema["properties"]["params"]["required"], serde_json::json!(["uid", "promql"]));
        assert!(query.description.contains("GET /api/ds/{uid}/query"), "{}", query.description);
        let json = serde_json::to_value(query).unwrap();
        assert_eq!(json["fetch"]["params"], serde_json::json!(["uid", "promql"]));
        let dom = generate(&profile("acme")).unwrap();
        assert!(dom.iter().all(|x| x.fetch.is_none()), "a DOM read carries no fetch contract");
    }

    #[test]
    fn an_upload_action_requires_value_and_grant_and_marks_its_spec() {
        let p = ConsoleProfile::from_yaml(
            r#"{"id":"desk","base_url":"https://desk.example.invalid","match":["desk.example.invalid"],
               "pages":[{"name":"ticket","route":"/t/{id}",
                 "actions":[{"name":"attach","locator":{"selector":"input#attachment"},"effect":"mutate","describes":"attaches evidence","file":{}}]}]}"#,
        )
        .unwrap();
        let t = generate(&p).unwrap();
        let up = t.iter().find(|x| x.name == "desk_ticket_act_attach").unwrap();
        assert_eq!(up.json_schema["required"], serde_json::json!(["authorized_by", "value"]));
        assert_eq!(up.upload, Some(crate::profile::FileInput {}));
        assert!(up.input.is_none());
        assert!(up.program.js().unwrap().contains("e.type === 'file'"));
        let json = serde_json::to_value(up).unwrap();
        assert_eq!(json["upload"], serde_json::json!({}));
        let send = generate(&chat_profile()).unwrap();
        let send = serde_json::to_value(send.iter().find(|x| x.name == "chat_channel_act_send").unwrap()).unwrap();
        assert!(send.get("upload").is_none());
    }

    #[test]
    fn event_streams_and_launch_reach_the_bundle() {
        let b = Bundle::compile(&[Profile::Browser(chat_profile())]).unwrap();
        let SiteTarget::Browser { events, launch, .. } = &b.sites[0].target else { panic!("browser") };
        assert_eq!(events.len(), 1);
        assert!(events[0].install_js.contains("MutationObserver"));
        assert!(events[0].install_js.contains("\"alert\""), "contains filter is lower-cased");
        assert!(events[0].drain_js.contains("splice(0)"));
        assert_eq!(launch.as_ref().unwrap().port, 9333);
    }

    #[test]
    fn generates_goto_read_and_act_tools() {
        let t = generate(&profile("acme")).unwrap();
        let names: Vec<&str> = t.iter().map(|x| x.name.as_str()).collect();
        assert!(names.contains(&"acme_cluster_goto"), "{names:?}");
        assert!(names.contains(&"acme_cluster_read_pods"), "{names:?}");
        assert!(names.contains(&"acme_cluster_act_refresh"), "{names:?}");
        assert!(names.contains(&"acme_cluster_act_delete_cluster"), "{names:?}");
    }

    #[test]
    fn every_tool_carries_a_real_json_schema() {
        // The host silently substitutes {additionalProperties:true} for a missing
        // schema, which makes a tool look like it accepts anything.
        for t in generate(&profile("acme")).unwrap() {
            assert_eq!(t.json_schema["type"], "object", "{}", t.name);
            assert!(t.json_schema.get("properties").is_some(), "{} has no properties", t.name);
            assert_eq!(
                t.json_schema["additionalProperties"], false,
                "{} must not accept arbitrary args",
                t.name
            );
        }
    }

    #[test]
    fn a_mutating_tool_requires_a_grant_argument() {
        let t = generate(&profile("acme")).unwrap();
        let del = t.iter().find(|x| x.name == "acme_cluster_act_delete_cluster").unwrap();
        assert_eq!(del.effect, Some(Effect::Mutate));
        assert_eq!(del.json_schema["required"][0], "authorized_by");
        // and it announces itself in the text a model actually reads
        assert!(del.description.starts_with("MUTATES the host"), "{}", del.description);
        assert!(del.description.contains("permanently destroys"));
    }

    #[test]
    fn an_observing_tool_takes_no_grant() {
        let t = generate(&profile("acme")).unwrap();
        let refresh = t.iter().find(|x| x.name == "acme_cluster_act_refresh").unwrap();
        assert_eq!(refresh.effect, Some(Effect::Observe));
        assert_eq!(refresh.json_schema["properties"], serde_json::json!({}));
    }

    #[test]
    fn goto_requires_its_route_parameters() {
        let t = generate(&profile("acme")).unwrap();
        let g = t.iter().find(|x| x.name == "acme_cluster_goto").unwrap();
        assert_eq!(g.json_schema["required"][0], "cluster_id");
        assert_eq!(
            g.url_template.as_deref(),
            Some("https://platform.example.invalid/clusters/{cluster_id}")
        );
    }

    #[test]
    fn colliding_tool_names_across_sites_are_refused() {
        // Two profiles with the SAME id: the host registry would accept the
        // duplicates and silently keep the last, so this must fail here.
        let err = Bundle::compile(&[profile("same").into(), profile("same").into()]).unwrap_err();
        assert!(err.to_string().contains("collision"), "{err}");
    }

    #[test]
    fn distinct_site_ids_do_not_collide() {
        let b = Bundle::compile(&[profile("alpha").into(), profile("beta").into()]).unwrap();
        assert_eq!(b.sites.len(), 2);
        assert_eq!(b.schema_version, SCHEMA_VERSION);
    }

    #[test]
    fn url_matching_selects_the_live_site() {
        let b = Bundle::compile(&[profile("alpha").into()]).unwrap();
        let hit = b.site_for_url("https://platform.example.invalid/clusters/69").unwrap();
        assert_eq!(hit.id, "alpha");
        assert!(b.site_for_url("https://elsewhere.test/x").is_none());
    }

    #[test]
    fn an_ambiguous_url_match_is_visible_rather_than_silently_resolved() {
        let mut a = profile("alpha");
        let mut c = profile("beta");
        a.match_urls = vec!["shared.example".to_string()];
        c.match_urls = vec!["shared.example".to_string()];
        let b = Bundle::compile(&[a.into(), c.into()]).unwrap();
        assert_eq!(b.sites_for_url("https://shared.example/x").len(), 2);
    }

    #[test]
    fn a_profile_with_no_match_patterns_claims_nothing() {
        // Not everything. An unreviewed draft must not silently own every tab.
        let mut p = profile("draft");
        p.match_urls.clear();
        let b = Bundle::compile(&[p.into()]).unwrap();
        assert!(b.site_for_url("https://anything.test/").is_none());
    }

    #[test]
    fn a_profile_without_an_id_is_refused() {
        let mut p = profile("acme");
        p.id = String::new();
        assert!(Bundle::compile(&[p.into()]).unwrap_err().to_string().contains("no 'id'"));
    }

    #[test]
    fn an_id_that_would_not_survive_a_tool_name_is_refused() {
        let mut p = profile("acme");
        p.id = "has spaces/and.dots".to_string();
        assert!(Bundle::compile(&[p.into()]).unwrap_err().to_string().contains("must be ASCII"));
    }

    #[test]
    fn slug_collapses_runs_and_trims() {
        assert_eq!(slug("delete-cluster"), "delete_cluster");
        assert_eq!(slug("a--b"), "a_b");
        assert_eq!(slug("-lead/trail-"), "lead_trail");
        assert_eq!(slug("Mixed Case"), "mixed_case");
    }

    #[test]
    fn route_params_are_ordered_and_deduplicated() {
        assert_eq!(route_params("/a/{x}/b/{y}/c/{x}"), vec!["x", "y"]);
        assert!(route_params("/no/params").is_empty());
    }

    fn calculator() -> Profile {
        Profile::from_yaml(include_str!("../../../sites/example-macos-app.yaml")).unwrap()
    }

    #[test]
    fn a_macos_app_profile_compiles_into_the_same_goto_read_act_vocabulary() {
        let b = Bundle::compile(&[calculator()]).unwrap();
        let s = &b.sites[0];
        assert!(matches!(&s.target, SiteTarget::MacosApp { bundle_id, tests } if bundle_id == "com.apple.calculator" && tests.len() == 1));
        let names: Vec<&str> = s.tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "example_calculator_keypad_goto",
                "example_calculator_keypad_read_display",
                "example_calculator_keypad_read_buttons",
                "example_calculator_keypad_read_sheet",
                "example_calculator_keypad_act_clear",
            ]
        );
        assert!(s.tools.iter().all(|t| t.program.ax().is_some() && t.program.js().is_none()));
        let clear = s.tools.last().unwrap();
        assert_eq!(clear.effect, Some(Effect::Mutate));
        assert_eq!(clear.json_schema["required"][0], "authorized_by");
        assert!(clear.description.starts_with("MUTATES the host: discards the current calculation"));
        assert!(s.match_urls().is_empty(), "a native target claims no tab");
        assert!(b.site_for_url("https://anything.test/").is_none());
    }

    #[test]
    fn a_set_value_tool_requires_the_value_and_a_grant_when_it_mutates() {
        let y = include_str!("../../../sites/example-macos-app.yaml")
            .replace("        describes: discards the current calculation", "        describes: types\n        perform: set-value");
        let b = Bundle::compile(&[Profile::from_yaml(&y).unwrap()]).unwrap();
        let t = b.sites[0].tools.last().unwrap();
        assert_eq!(t.json_schema["required"], serde_json::json!(["authorized_by", "value"]));
        assert_eq!(t.json_schema["additionalProperties"], false);
    }

    #[test]
    fn the_bundle_names_each_sites_target_and_program_in_its_json() {
        let b = Bundle::compile(&[profile("acme").into(), calculator()]).unwrap();
        let j = serde_json::to_value(&b).unwrap();
        assert_eq!(j["schema_version"], 2);
        assert_eq!(j["sites"][0]["target"], "browser");
        assert_eq!(j["sites"][0]["base_url"], "https://platform.example.invalid");
        assert!(j["sites"][0]["tools"][0]["js"].is_string());
        assert_eq!(j["sites"][1]["target"], "macos-app");
        assert_eq!(j["sites"][1]["bundle_id"], "com.apple.calculator");
        assert!(j["sites"][1].get("base_url").is_none());
        assert_eq!(j["sites"][1]["tools"][0]["ax"]["op"], "ready");
        assert_eq!(j["sites"][1]["tools"][1]["ax"]["op"], "read");
        assert_eq!(j["sites"][1]["tools"][1]["ax"]["read"]["locator"]["within"]["role"], "AXWindow");
        let back: Bundle = serde_json::from_value(j).unwrap();
        assert_eq!(back, b);
    }

    #[test]
    fn a_desktop_profile_compiles_into_planned_tools_and_a_mutate_keeps_the_grant() {
        let y = include_str!("../../../sites/example-desktop.yaml").replace(
            "      - name: find\n        effect: observe",
            "      - name: find\n        effect: mutate\n        describes: types into the search box",
        );
        let b = Bundle::compile(&[Profile::from_yaml(&y).unwrap()]).unwrap();
        let s = &b.sites[0];
        assert!(matches!(&s.target, SiteTarget::Desktop { app, tier, .. } if app == "System Settings" && *tier == crate::desktop::Tier::Full));
        assert!(s.match_urls().is_empty());
        assert!(s.tools.iter().all(|t| t.program.desktop().is_some()));
        let find = s.tools.iter().find(|t| t.name == "example_system_settings_search_act_find").unwrap();
        assert_eq!(find.json_schema["required"], serde_json::json!(["authorized_by", "params"]));
        assert!(find.description.starts_with("MUTATES the host"));
        let j = serde_json::to_value(&b).unwrap();
        assert_eq!(j["sites"][0]["target"], "desktop");
        assert_eq!(j["sites"][0]["tools"][0]["desktop"]["op"], "ready");
        let back: Bundle = serde_json::from_value(j).unwrap();
        assert_eq!(back, b);
    }

    #[test]
    fn the_bundle_round_trips_through_json() {
        let b = Bundle::compile(&[profile("acme").into()]).unwrap();
        let s = serde_json::to_string(&b).unwrap();
        let back: Bundle = serde_json::from_str(&s).unwrap();
        assert_eq!(b, back, "the TS server reads exactly what was written");
    }
}
