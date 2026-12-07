use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use curupira_sites::{Budget, Bundle, FormSignin, Posture, Profile, Reconcile, StrayMode, TabMode, StackProvenance, Workspace, WorkspaceTab};
use figment::value::magic::RelativePathBuf;
use serde::Deserialize;

pub const APP: &str = "curupira-sites";
pub const ENV_PREFIX: &str = "CURUPIRA_SITES_STACK_";

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Stack {
    #[serde(default)]
    pub sites: BTreeMap<String, SiteEntry>,
    #[serde(default)]
    pub workspaces: BTreeMap<String, WorkspaceEntry>,
    #[serde(default)]
    pub postures: BTreeMap<String, PostureEntry>,
    #[serde(default)]
    pub budget: Budget,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PostureEntry {
    #[serde(default = "on")]
    pub enabled: bool,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub workspaces: Vec<String>,
    #[serde(default)]
    pub hours: Option<[u8; 2]>,
    #[serde(default)]
    pub days: Vec<u8>,
    #[serde(default = "thirty")]
    pub interval_minutes: u32,
    #[serde(default)]
    pub signin: BTreeMap<String, SigninEntry>,
    #[serde(default)]
    pub notify: Option<String>,
    #[serde(default)]
    pub reconcile: Option<ReconcileEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ReconcileEntry {
    #[serde(default = "on")]
    pub enabled: bool,
    #[serde(default = "sixty")]
    pub tick_seconds: u32,
    #[serde(default = "enforce")]
    pub tabs: TabMode,
    #[serde(default = "question")]
    pub strays: StrayMode,
    #[serde(default)]
    pub allow: BTreeMap<String, AllowEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AllowEntry {
    #[serde(default = "on")]
    pub enabled: bool,
    #[serde(rename = "match")]
    pub match_url: String,
}

const fn sixty() -> u32 {
    60
}

const fn enforce() -> TabMode {
    TabMode::Enforce
}

const fn question() -> StrayMode {
    StrayMode::Question
}

#[derive(Debug, Clone, Deserialize)]
pub struct SigninEntry {
    #[serde(default = "on")]
    pub enabled: bool,
    #[serde(rename = "match")]
    pub match_url: String,
    pub user_file: String,
    pub password_file: String,
    #[serde(default)]
    pub user_selector: Option<String>,
    #[serde(default)]
    pub password_selector: Option<String>,
}

const fn thirty() -> u32 {
    30
}

#[derive(Debug, Clone, Deserialize)]
pub struct SiteEntry {
    #[serde(default = "on")]
    pub enabled: bool,
    #[serde(default)]
    pub file: Option<RelativePathBuf>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WorkspaceEntry {
    #[serde(default = "on")]
    pub enabled: bool,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub tabs: BTreeMap<String, TabEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TabEntry {
    #[serde(default = "on")]
    pub enabled: bool,
    #[serde(default)]
    pub order: i64,
    #[serde(default)]
    pub site: Option<String>,
    #[serde(default)]
    pub page: Option<String>,
    #[serde(default)]
    pub params: BTreeMap<String, String>,
    #[serde(default)]
    pub url: Option<String>,
}

const fn on() -> bool {
    true
}

pub fn layers(start: &Path) -> Result<Vec<PathBuf>, shikumi::ShikumiError> {
    match shikumi::ConfigDiscovery::new(APP)
        .hierarchical()
        .start_dir(start)
        .discover_all()
    {
        Ok(p) => Ok(p),
        Err(shikumi::ShikumiError::NotFound { .. }) => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

pub fn load(paths: &[PathBuf]) -> Result<Stack, shikumi::ShikumiError> {
    if paths.is_empty() {
        return Ok(Stack::default());
    }
    Ok(shikumi::ConfigStore::<Stack>::load_merged(paths, ENV_PREFIX)?
        .get()
        .as_ref()
        .clone())
}

pub fn compile(stack: &Stack, layers: &[PathBuf]) -> Bundle {
    let mut refused = Vec::new();
    let mut profiles: Vec<Profile> = Vec::new();

    for (id, entry) in stack.sites.iter().filter(|(_, e)| e.enabled) {
        let Some(file) = &entry.file else {
            refused.push(format!("site '{id}': enabled but no layer names its `file`"));
            continue;
        };
        let path = file.relative();
        let parsed = std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|t| Profile::from_yaml(&t).map_err(|e| e.to_string()))
            .and_then(|p| p.validate().map(|()| p).map_err(|e| e.to_string()));
        match parsed {
            Ok(p) if p.id() != id => refused.push(format!(
                "site '{id}': {} declares id '{}'; the stack key and the profile id must agree",
                path.display(),
                p.id()
            )),
            Ok(p) => {
                refused.extend(p.refused().iter().map(|r| format!("site '{id}': {r}")));
                profiles.push(p);
            }
            Err(e) => refused.push(format!("site '{id}': {}: {e}", path.display())),
        }
    }

    let mut bundle = match Bundle::compile(&profiles) {
        Ok(b) => b,
        Err(e) => {
            refused.push(format!("bundle: {e}; no site loaded"));
            Bundle { schema_version: curupira_sites::toolgen::SCHEMA_VERSION, ..Bundle::default() }
        }
    };

    let by_id: BTreeMap<&str, &Profile> = profiles.iter().map(|p| (p.id(), p)).collect();
    for (name, ws) in stack.workspaces.iter().filter(|(_, w)| w.enabled) {
        let mut tabs: Vec<(&String, &TabEntry)> = ws.tabs.iter().filter(|(_, t)| t.enabled).collect();
        tabs.sort_by(|a, b| a.1.order.cmp(&b.1.order).then(a.0.cmp(b.0)));
        let resolved = tabs
            .into_iter()
            .filter_map(|(key, tab)| match resolve_tab(key, tab, &by_id) {
                Ok(t) => Some(t),
                Err(e) => {
                    refused.push(format!("workspace '{name}' tab '{key}': {e}"));
                    None
                }
            })
            .collect();
        bundle.workspaces.push(Workspace {
            name: name.clone(),
            description: ws.description.clone(),
            tabs: resolved,
        });
    }

    let ws_names: Vec<&str> = bundle.workspaces.iter().map(|w| w.name.as_str()).collect();
    for (name, p) in stack.postures.iter().filter(|(_, p)| p.enabled) {
        match check_posture(name, p, &ws_names) {
            Ok(()) => bundle.postures.push(Posture {
                name: name.clone(),
                description: p.description.clone(),
                workspaces: p.workspaces.clone(),
                hours: p.hours,
                days: p.days.clone(),
                interval_minutes: p.interval_minutes,
                signin: p
                    .signin
                    .values()
                    .filter(|s| s.enabled)
                    .map(|s| FormSignin {
                        match_url: s.match_url.clone(),
                        user_file: s.user_file.clone(),
                        password_file: s.password_file.clone(),
                        user_selector: s.user_selector.clone(),
                        password_selector: s.password_selector.clone(),
                    })
                    .collect(),
                notify: p.notify.clone(),
                reconcile: p.reconcile.as_ref().filter(|r| r.enabled).map(|r| Reconcile {
                    tick_seconds: r.tick_seconds,
                    tabs: r.tabs,
                    strays: r.strays,
                    allow: r.allow.values().filter(|a| a.enabled).map(|a| a.match_url.clone()).collect(),
                }),
            }),
            Err(e) => refused.push(format!("posture '{name}': {e}")),
        }
    }

    bundle.budget = Some(match stack.budget.check() {
        Ok(()) => stack.budget.clone(),
        Err(e) => {
            refused.push(format!("{e}; the default budget holds"));
            Budget::default()
        }
    });

    bundle.stack = Some(StackProvenance {
        layers: layers.iter().map(|p| p.display().to_string()).collect(),
        refused,
    });
    bundle
}

fn check_posture(name: &str, p: &PostureEntry, workspaces: &[&str]) -> Result<(), String> {
    if let Some(missing) = p.workspaces.iter().find(|w| !workspaces.contains(&w.as_str())) {
        return Err(format!("names workspace '{missing}', which no layer defines or which is disabled"));
    }
    if let Some([from, to]) = p.hours {
        if from >= to || to > 24 {
            return Err(format!("hours [{from}, {to}] must satisfy from < to <= 24"));
        }
    }
    if let Some(d) = p.days.iter().find(|d| **d > 6) {
        return Err(format!("day {d} is not 0 (Sunday) to 6 (Saturday)"));
    }
    if let Some(r) = p.reconcile.as_ref().filter(|r| r.enabled && r.tick_seconds < 10) {
        return Err(format!("reconcile.tick_seconds {} must be at least 10", r.tick_seconds));
    }
    if p.interval_minutes == 0 {
        return Err(format!("{name}: interval_minutes must be at least 1"));
    }
    Ok(())
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn resolve_tab(key: &str, tab: &TabEntry, sites: &BTreeMap<&str, &Profile>) -> Result<WorkspaceTab, String> {
    match (&tab.site, &tab.url) {
        (Some(_), Some(_)) => Err("names both `site` and `url`; pick one".into()),
        (None, None) => Err("names neither `site` nor `url`".into()),
        (None, Some(url)) => Ok(WorkspaceTab { key: key.into(), url: url.clone(), site: None, page: None }),
        (Some(site), None) => {
            let Some(profile) = sites.get(site.as_str()) else {
                return Err(format!("site '{site}' is not an enabled, loaded site of this stack"));
            };
            let Profile::Browser(p) = profile else {
                return Err(format!("site '{site}' is a macos-app; open it with site_goto"));
            };
            let base = p.base_url.trim_end_matches('/');
            let url = match &tab.page {
                None => base.to_string(),
                Some(page) => {
                    let Some(pg) = p.pages.iter().find(|x| &x.name == page) else {
                        return Err(format!("site '{site}' has no page '{page}'"));
                    };
                    let bounded = match &pg.window {
                        Some(w) => w.bound(tab.params.get(w.knob()).map(String::as_str), now_ms()).map_err(|e| e.to_string())?,
                        None => curupira_sites::Bounded::default(),
                    };
                    let mut route = pg.route.clone();
                    for (k, v) in tab.params.iter().chain(bounded.substitute.iter()) {
                        route = route.replace(&format!("{{{k}}}"), v);
                    }
                    if let Some(open) = route.find('{') {
                        return Err(format!("route '{}' still has an unfilled param at '{}'", pg.route, &route[open..]));
                    }
                    bounded.apply(&format!("{base}{route}"))
                }
            };
            Ok(WorkspaceTab { key: key.into(), url, site: Some(site.clone()), page: tab.page.clone() })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const PROFILE: &str = "id: logs\nbase_url: https://logs.example.invalid/\nmatch: [logs.example.invalid]\npages:\n  - name: search\n    route: /app/search?q={q}\n    ready: [!url-contains \"/app/search\"]\n";

    fn layered() -> (tempfile::TempDir, Vec<PathBuf>) {
        let root = tempfile::tempdir().unwrap();
        let user = root.path().join("user");
        let repo = root.path().join("repo");
        fs::create_dir_all(user.join("sites")).unwrap();
        fs::create_dir_all(&repo).unwrap();
        fs::write(user.join("sites/logs.yaml"), PROFILE).unwrap();
        fs::write(
            user.join("curupira-sites.yaml"),
            "sites:\n  logs: { file: sites/logs.yaml }\n  ghost: { file: sites/missing.yaml }\nworkspaces:\n  incident:\n    description: base\n    tabs:\n      logs: { site: logs, page: search, params: { q: error }, order: 1 }\n      status: { url: https://status.example.invalid, order: 2 }\n",
        )
        .unwrap();
        fs::write(
            repo.join(".curupira-sites.yaml"),
            "sites:\n  ghost: { enabled: false }\nworkspaces:\n  incident:\n    description: repo\n    tabs:\n      status: { enabled: false }\n      board: { url: https://board.example.invalid, order: 0 }\n      broken: { site: nope }\n",
        )
        .unwrap();
        let paths = vec![user.join("curupira-sites.yaml"), repo.join(".curupira-sites.yaml")];
        (root, paths)
    }

    #[test]
    fn postures_merge_per_field_and_a_bad_one_is_refused_alone() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("a.yaml");
        let b = root.path().join("b.yaml");
        fs::write(
            &a,
            "workspaces:\n  morning: { tabs: { s: { url: https://status.example.invalid } } }\npostures:\n  warm:\n    workspaces: [morning]\n    hours: [8, 19]\n    days: [1, 2, 3, 4, 5]\n    reconcile:\n      allow:\n        newtab: { match: \"chrome://\" }\n        gone: { enabled: false, match: x }\n    signin:\n      logs: { match: logs.example.invalid, user_file: /u, password_file: /p }\n  broken:\n    workspaces: [nope]\n",
        )
        .unwrap();
        fs::write(&b, "postures:\n  warm:\n    interval_minutes: 15\n    signin:\n      logs: { enabled: false, match: x, user_file: x, password_file: x }\n").unwrap();
        let paths = vec![a, b];
        let bundle = compile(&load(&paths).unwrap(), &paths);
        assert_eq!(bundle.postures.len(), 1);
        let warm = &bundle.postures[0];
        assert_eq!(warm.name, "warm");
        assert_eq!(warm.workspaces, vec!["morning"]);
        assert_eq!(warm.hours, Some([8, 19]));
        assert_eq!(warm.interval_minutes, 15);
        assert!(warm.signin.is_empty(), "the higher layer configured the sign-in rule off");
        assert_eq!(warm.reconcile.as_ref().map(|r| (r.tabs, r.strays, r.tick_seconds, r.allow.clone())), Some((TabMode::Enforce, StrayMode::Question, 60, vec!["chrome://".to_string()])));
        let refused = &bundle.stack.as_ref().unwrap().refused;
        assert!(refused.iter().any(|r| r.contains("posture 'broken'") && r.contains("nope")), "{refused:?}");
    }

    const WINDOWED: &str = "id: logs\nbase_url: https://logs.example.invalid/\nmatch: [logs.example.invalid]\npages:\n  - name: search\n    route: /app/search?q={q}&earliest={earliest}\n    ready: [!url-contains \"/app/search\"]\n    window: { kind: relative, param: earliest, default: -24h }\n  - name: dash\n    route: /d/{id}\n    ready: [!url-contains \"/d/\"]\n    window: { kind: epoch-ms, from: from_ts, to: to_ts, default: -1h, max: -7d }\n";

    fn windowed(tabs: &str) -> Bundle {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("logs.yaml"), WINDOWED).unwrap();
        let layer = root.path().join("curupira-sites.yaml");
        fs::write(&layer, format!("sites:\n  logs: {{ file: logs.yaml }}\nworkspaces:\n  w:\n    tabs:\n{tabs}")).unwrap();
        let paths = vec![layer];
        compile(&load(&paths).unwrap(), &paths)
    }

    #[test]
    fn a_windowed_tab_gets_the_default_bound_and_an_unbounded_one_is_refused_alone() {
        let b = windowed("      fill: { site: logs, page: search, params: { q: err } }\n      keep: { site: logs, page: search, params: { q: err, earliest: -15m } }\n      all: { site: logs, page: search, params: { q: err, earliest: \"0\" } }\n      dash: { site: logs, page: dash, params: { id: abc } }\n");
        let urls: BTreeMap<&str, &str> = b.workspaces[0].tabs.iter().map(|t| (t.key.as_str(), t.url.as_str())).collect();
        assert_eq!(urls["fill"], "https://logs.example.invalid/app/search?q=err&earliest=-24h");
        assert_eq!(urls["keep"], "https://logs.example.invalid/app/search?q=err&earliest=-15m");
        assert!(urls["dash"].starts_with("https://logs.example.invalid/d/abc?from_ts="), "{}", urls["dash"]);
        assert!(!urls.contains_key("all"));
        let refused = &b.stack.as_ref().unwrap().refused;
        assert!(refused.iter().any(|r| r.contains("tab 'all'") && r.contains("'0'")), "{refused:?}");
    }

    #[test]
    fn the_budget_defaults_merges_per_field_and_a_bad_one_falls_back_to_the_default() {
        let b = windowed("      dash: { site: logs, page: dash, params: { id: abc } }\n");
        assert_eq!(b.budget, Some(Budget::default()));
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("a.yaml");
        let c = root.path().join("c.yaml");
        fs::write(&a, "budget: { max_tabs: 20 }\n").unwrap();
        fs::write(&c, "budget: { tab_memory_mb: 1024 }\n").unwrap();
        let paths = vec![a.clone(), c];
        let got = compile(&load(&paths).unwrap(), &paths).budget.unwrap();
        assert_eq!((got.max_tabs, got.tab_memory_mb, got.chrome_memory_mb), (20, 1024, 8192));
        fs::write(&a, "budget: { max_tabs: 0 }\n").unwrap();
        let paths = vec![a];
        let bad = compile(&load(&paths).unwrap(), &paths);
        assert_eq!(bad.budget, Some(Budget::default()));
        assert!(bad.stack.unwrap().refused.iter().any(|r| r.contains("max_tabs")));
    }

    #[test]
    fn repo_layer_overrides_user_layer_per_key() {
        let (_root, paths) = layered();
        let b = compile(&load(&paths).unwrap(), &paths);
        assert_eq!(b.sites.len(), 1);
        let ws = &b.workspaces[0];
        assert_eq!(ws.description.as_deref(), Some("repo"));
        let keys: Vec<&str> = ws.tabs.iter().map(|t| t.key.as_str()).collect();
        assert_eq!(keys, ["board", "logs"]);
        assert_eq!(ws.tabs[1].url, "https://logs.example.invalid/app/search?q=error");
    }

    #[test]
    fn a_bad_entry_is_refused_alone() {
        let (_root, paths) = layered();
        let b = compile(&load(&paths).unwrap(), &paths);
        let refused = &b.stack.as_ref().unwrap().refused;
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert!(refused[0].contains("tab 'broken'"));
        assert_eq!(b.workspaces[0].tabs.len(), 2);
    }

    #[test]
    fn a_fetch_read_that_leaves_the_origin_is_refused_alone() {
        let root = tempfile::tempdir().unwrap();
        fs::write(
            root.path().join("api.yaml"),
            "id: api\nbase_url: https://api.example.com\nmatch: [api.example.com]\npages:\n  - name: home\n    route: /\n    reads:\n      - name: rules\n        locator: !fetch \"/api/v1/rules\"\n        kind: !json \"/data\"\n      - name: away\n        locator: !fetch \"https://elsewhere.example.com/api\"\n        kind: !json \"\"\n",
        )
        .unwrap();
        let layer = root.path().join("curupira-sites.yaml");
        fs::write(&layer, "sites:\n  api: { file: api.yaml }\n").unwrap();
        let paths = vec![layer];
        let b = compile(&load(&paths).unwrap(), &paths);
        let names: Vec<&str> = b.sites[0].tools.iter().map(|t| t.name.as_str()).collect();
        assert!(names.contains(&"api_home_read_rules"), "{names:?}");
        assert!(!names.iter().any(|n| n.contains("away")), "{names:?}");
        let refused = &b.stack.as_ref().unwrap().refused;
        assert!(refused.iter().any(|r| r.contains("site 'api'") && r.contains("home.away")), "{refused:?}");
    }

    #[test]
    fn a_missing_profile_file_does_not_take_down_its_siblings() {
        let (_root, mut paths) = layered();
        paths.pop();
        let b = compile(&load(&paths).unwrap(), &paths);
        assert_eq!(b.sites.len(), 1);
        assert!(b.stack.unwrap().refused.iter().any(|r| r.contains("site 'ghost'")));
    }

    #[test]
    fn hierarchical_discovery_finds_the_repo_layer_last() {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("a/b");
        fs::create_dir_all(&repo).unwrap();
        fs::write(root.path().join("a/.curupira-sites.yaml"), "{}").unwrap();
        fs::write(repo.join(".curupira-sites.yaml"), "{}").unwrap();
        fs::write(repo.join(".curupira-sites-akeyless.yaml"), "{}").unwrap();
        let found = layers(&repo).unwrap();
        let tail: Vec<String> = found
            .iter()
            .rev()
            .take(3)
            .map(|p| p.strip_prefix(root.path()).unwrap_or(p).display().to_string())
            .collect();
        assert_eq!(tail, ["a/b/.curupira-sites-akeyless.yaml", "a/b/.curupira-sites.yaml", "a/.curupira-sites.yaml"]);
    }
}
