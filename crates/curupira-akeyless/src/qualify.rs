use std::collections::BTreeMap;
use std::fmt;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use curupira_sites::{Authorization, Effect};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::client::{op_effect, AkeylessClient, CallOutcome, Credential, Session};
use crate::error::AkeylessError;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Suite {
    pub prefix: String,
    #[serde(default)]
    pub scope_rules: Vec<String>,
    #[serde(default)]
    pub residue: Vec<ResidueProbe>,
    #[serde(default)]
    pub features: Vec<Feature>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResidueProbe {
    pub op: String,
    #[serde(default = "empty_object")]
    pub body: Value,
    pub list: String,
    pub name: String,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum IdentityKind {
    #[default]
    Scoped,
    Admin,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Blocker {
    pub by: String,
    pub reason: String,
    #[serde(default)]
    pub skip: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Feature {
    pub id: String,
    pub area: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub ops: Vec<String>,
    #[serde(default)]
    pub services: Vec<String>,
    #[serde(default)]
    pub console: Vec<String>,
    #[serde(default)]
    pub identity: IdentityKind,
    #[serde(default)]
    pub observe: bool,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub blocked: Option<Blocker>,
    #[serde(default)]
    pub needs: Option<String>,
    #[serde(default)]
    pub steps: Vec<Step>,
    #[serde(default)]
    pub teardown: Vec<Step>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Expect {
    #[default]
    Ok,
    Error,
    Any,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub op: String,
    #[serde(default = "empty_object")]
    pub body: Value,
    #[serde(default)]
    pub expect: Expect,
    #[serde(default)]
    pub error_contains: Option<String>,
    #[serde(default)]
    pub save: BTreeMap<String, String>,
    #[serde(default)]
    pub check: BTreeMap<String, Value>,
    #[serde(default)]
    pub non_empty: Vec<String>,
    #[serde(default)]
    pub unauthenticated: bool,
}

pub(crate) fn yes() -> bool {
    true
}

fn empty_object() -> Value {
    Value::Object(serde_json::Map::new())
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    Pass,
    Found,
    Fail,
    Refused,
    Blind,
    Blocked,
    Off,
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::Pass => "pass",
            Self::Found => "found",
            Self::Fail => "fail",
            Self::Refused => "refused",
            Self::Blind => "blind",
            Self::Blocked => "blocked",
            Self::Off => "off",
        };
        f.write_str(s)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Receipt {
    pub run_id: String,
    pub feature: String,
    pub area: String,
    pub phase: String,
    pub outcome: Outcome,
    pub observed: Outcome,
    pub blocker: Option<String>,
    pub identity: String,
    pub step: Option<u32>,
    pub op: Option<String>,
    pub status: Option<u16>,
    pub latency_ms: u64,
    pub steps_run: u32,
    pub error: Option<String>,
    pub started_at_ms: u64,
}

#[derive(Debug)]
pub enum StepFault {
    Unbound(String),
    Scope(String),
    Call { op: String, status: Option<u16>, observed: Outcome, detail: String },
    Expectation { op: String, status: u16, detail: String },
}

impl fmt::Display for StepFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unbound(v) => write!(f, "unbound variable ${{{v}}}"),
            Self::Scope(detail) => write!(f, "scope guard refused the call: {detail}"),
            Self::Call { op, status, detail, .. } => match status {
                Some(s) => write!(f, "{op} answered {s}: {detail}"),
                None => write!(f, "{op}: {detail}"),
            },
            Self::Expectation { op, status, detail } => write!(f, "{op} answered {status}: {detail}"),
        }
    }
}

impl StepFault {
    fn observed(&self) -> Outcome {
        match self {
            Self::Call { observed, .. } => *observed,
            Self::Scope(_) => Outcome::Refused,
            Self::Unbound(_) | Self::Expectation { .. } => Outcome::Fail,
        }
    }

    fn status(&self) -> Option<u16> {
        match self {
            Self::Call { status, .. } => *status,
            Self::Expectation { status, .. } => Some(*status),
            Self::Unbound(_) | Self::Scope(_) => None,
        }
    }
}

pub const NAME_KEYS: &[&str] = &[
    "name", "path", "role-name", "am-name", "auth-method-name", "target-name", "item-name",
    "new-name", "folder-name", "cert-issuer-name", "key-name", "tokenizer-name", "source", "target",
    "signer-key-name", "encryption-key-name",
];

#[must_use]
pub fn within_root(body: &Value, root: &str) -> Result<(), String> {
    let Value::Object(map) = body else {
        return Err("body is not an object".into());
    };
    let root = root.trim_end_matches('/');
    let below = format!("{root}/");
    let mut anchored = false;
    for key in NAME_KEYS {
        if let Some(Value::String(v)) = map.get(*key) {
            if v == root || v.starts_with(&below) {
                anchored = true;
            } else {
                return Err(format!("{key}={v} is outside {root}"));
            }
        }
    }
    if anchored {
        Ok(())
    } else {
        Err(format!("no name field under {root}"))
    }
}

#[must_use]
pub fn classify(status: u16, body: &Value) -> Outcome {
    let text = body.to_string().to_ascii_lowercase();
    if matches!(status, 401 | 403)
        || text.contains("unauthorized")
        || text.contains("permission denied")
        || text.contains("access denied")
        || text.contains("not authorized")
    {
        Outcome::Refused
    } else if matches!(status, 502..=504) {
        Outcome::Blind
    } else {
        Outcome::Fail
    }
}

pub fn render(value: &Value, vars: &BTreeMap<String, Value>) -> Result<Value, StepFault> {
    match value {
        Value::String(s) => render_str(s, vars),
        Value::Array(items) => items.iter().map(|v| render(v, vars)).collect::<Result<Vec<_>, _>>().map(Value::Array),
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                out.insert(k.clone(), render(v, vars)?);
            }
            Ok(Value::Object(out))
        }
        other => Ok(other.clone()),
    }
}

fn render_str(s: &str, vars: &BTreeMap<String, Value>) -> Result<Value, StepFault> {
    if let Some(name) = s.strip_prefix("${").and_then(|r| r.strip_suffix('}')) {
        if !name.contains("${") && !name.contains('}') {
            return vars.get(name).cloned().ok_or_else(|| StepFault::Unbound(name.to_string()));
        }
    }
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let name = &after[..end];
        let v = vars.get(name).ok_or_else(|| StepFault::Unbound(name.to_string()))?;
        match v {
            Value::String(t) => out.push_str(t),
            other => out.push_str(&other.to_string()),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(Value::String(out))
}

pub fn render_pointer(raw: &str, vars: &BTreeMap<String, Value>) -> Result<String, StepFault> {
    let escaped: BTreeMap<String, Value> = vars
        .iter()
        .map(|(k, v)| {
            let s = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            (k.clone(), Value::String(s.replace('~', "~0").replace('/', "~1")))
        })
        .collect();
    match render_str(raw, &escaped)? {
        Value::String(s) => Ok(s),
        other => Ok(other.to_string()),
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(n).collect();
        t.push_str("...");
        t
    }
}

fn body_text(body: &Value) -> String {
    match body {
        Value::String(s) => truncate(s, 400),
        other => truncate(&other.to_string(), 400),
    }
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[must_use]
pub fn new_run_id() -> String {
    format!("r{}", now_ms() / 1000)
}

pub struct Runner<'a> {
    client: &'a AkeylessClient,
    admin: &'a Session,
    scoped: Option<Session>,
    auth: Authorization,
    run_id: String,
    root: String,
    receipts: Vec<Receipt>,
}

struct StepsOutcome {
    latency_ms: u64,
    steps_run: u32,
    fault: Option<(u32, String, StepFault)>,
}

impl<'a> Runner<'a> {
    pub fn new(client: &'a AkeylessClient, admin: &'a Session, suite: &Suite, run_id: String, grant: &str) -> Result<Self, String> {
        let prefix = suite.prefix.trim_end_matches('/');
        if prefix.is_empty() || !prefix.starts_with('/') {
            return Err(format!("suite prefix '{}' must be an absolute path below /", suite.prefix));
        }
        let root = format!("{prefix}/{run_id}");
        let auth = Authorization::grant(format!("akeyless.qualify:{root}"), grant.to_string());
        Ok(Self { client, admin, scoped: None, auth, run_id, root, receipts: Vec::new() })
    }

    #[must_use]
    pub fn root(&self) -> &str {
        &self.root
    }

    fn base_vars(&self, feature: &str) -> BTreeMap<String, Value> {
        let mut vars = BTreeMap::new();
        vars.insert("run".into(), Value::String(self.run_id.clone()));
        vars.insert("root".into(), Value::String(self.root.clone()));
        vars.insert("feature".into(), Value::String(feature.to_string()));
        vars.insert("dir".into(), Value::String(format!("{}/{feature}", self.root)));
        vars.insert("uniq".into(), Value::String(format!("q{}{}", self.run_id.trim_start_matches('r'), feature.replace(['/', '-'], ""))));
        vars
    }

    async fn exec(&self, session: Option<&Session>, step: &Step, vars: &mut BTreeMap<String, Value>) -> Result<CallOutcome, (StepFault, u64)> {
        let body = render(&step.body, vars).map_err(|f| (f, 0))?;
        if op_effect(&step.op) == Effect::Mutate {
            within_root(&body, &self.root).map_err(|d| (StepFault::Scope(d), 0))?;
        }
        let session = if step.unauthenticated { None } else { session };
        let out = self
            .client
            .call(session, &step.op, body, Some(&self.auth))
            .await
            .map_err(|e| match e {
                AkeylessError::Transport { op, detail } => StepFault::Call { op, status: None, observed: Outcome::Blind, detail },
                other => StepFault::Call { op: step.op.clone(), status: None, observed: Outcome::Fail, detail: other.to_string() },
            })
            .map_err(|f| (f, 0))?;
        judge(step, &out, vars).map_err(|f| (f, out.latency_ms))?;
        Ok(out)
    }

    async fn run_steps(&self, session: Option<&Session>, steps: &[Step], vars: &mut BTreeMap<String, Value>) -> StepsOutcome {
        let mut latency_ms = 0;
        let mut steps_run = 0;
        for (i, step) in steps.iter().enumerate() {
            let idx = u32::try_from(i).unwrap_or(u32::MAX);
            steps_run += 1;
            match self.exec(session, step, vars).await {
                Ok(out) => latency_ms += out.latency_ms,
                Err((fault, spent)) => return StepsOutcome { latency_ms: latency_ms + spent, steps_run, fault: Some((idx, step.op.clone(), fault)) },
            }
        }
        StepsOutcome { latency_ms, steps_run, fault: None }
    }

    fn receipt(&self, feature: &Feature, phase: &str, outcome: Outcome, observed: Outcome, identity: &str, started: u64) -> Receipt {
        Receipt {
            run_id: self.run_id.clone(),
            feature: feature.id.clone(),
            area: feature.area.clone(),
            phase: phase.into(),
            outcome,
            observed,
            blocker: feature.blocked.as_ref().map(|b| b.by.clone()),
            identity: identity.into(),
            step: None,
            op: None,
            status: None,
            latency_ms: 0,
            steps_run: 0,
            error: None,
            started_at_ms: started,
        }
    }

    pub async fn mint_scoped(&mut self, credential_label: &str, scope_rules: &[String]) {
        let started = now_ms();
        let meta = harness_feature("scoped-identity");
        if scope_rules.is_empty() {
            let mut r = self.receipt(&meta, "identity", Outcome::Off, Outcome::Off, "admin", started);
            r.error = Some("suite declares no scope_rules; every feature runs as the admin identity".into());
            self.receipts.push(r);
            return;
        }
        let mut vars = self.base_vars("identity");
        vars.insert("am".into(), Value::String(format!("{}/{credential_label}-am", self.root)));
        vars.insert("role".into(), Value::String(format!("{}/{credential_label}-role", self.root)));
        let mut steps = vec![
            step("auth-method-create-api-key", serde_json::json!({"name": "${am}"}), &[("access_id", "/access_id"), ("access_key", "/access_key")]),
            step("create-role", serde_json::json!({"name": "${role}"}), &[]),
        ];
        for rule in scope_rules {
            steps.push(step(
                "set-role-rule",
                serde_json::json!({"role-name": "${role}", "path": format!("{}/*", self.root), "capability": ["create", "read", "update", "delete", "list"], "rule-type": rule}),
                &[],
            ));
        }
        steps.push(step("assoc-role-am", serde_json::json!({"role-name": "${role}", "am-name": "${am}"}), &[]));
        let out = self.run_steps(Some(self.admin), &steps, &mut vars).await;
        let mut r = self.receipt(&meta, "identity", Outcome::Pass, Outcome::Pass, "admin", started);
        r.latency_ms = out.latency_ms;
        r.steps_run = out.steps_run;
        if let Some((i, op, fault)) = out.fault {
            r.outcome = Outcome::Fail;
            r.observed = fault.observed();
            r.step = Some(i);
            r.op = Some(op);
            r.status = fault.status();
            r.error = Some(fault.to_string());
            self.receipts.push(r);
            return;
        }
        let (Some(Value::String(id)), Some(Value::String(key))) = (vars.remove("access_id"), vars.remove("access_key")) else {
            r.outcome = Outcome::Fail;
            r.error = Some("auth-method-create-api-key returned no access id or key".into());
            self.receipts.push(r);
            return;
        };
        match self.client.authenticate_with(&Credential::AccessKey { access_id: id, access_key: key }).await {
            Ok(session) => {
                self.scoped = Some(session);
                self.receipts.push(r);
            }
            Err(e) => {
                r.outcome = Outcome::Fail;
                r.observed = Outcome::Fail;
                r.op = Some("auth".into());
                r.error = Some(truncate(&e.to_string(), 400));
                self.receipts.push(r);
            }
        }
    }

    pub async fn retire_scoped(&mut self, credential_label: &str, scope_rules: &[String]) {
        if scope_rules.is_empty() {
            return;
        }
        let started = now_ms();
        let mut vars = self.base_vars("identity");
        vars.insert("am".into(), Value::String(format!("{}/{credential_label}-am", self.root)));
        vars.insert("role".into(), Value::String(format!("{}/{credential_label}-role", self.root)));
        let steps = [
            step_any("delete-role", serde_json::json!({"name": "${role}"})),
            step_any("delete-auth-method", serde_json::json!({"name": "${am}"})),
        ];
        let out = self.run_steps(Some(self.admin), &steps, &mut vars).await;
        let meta = harness_feature("scoped-identity");
        let mut r = self.receipt(&meta, "teardown", Outcome::Pass, Outcome::Pass, "admin", started);
        r.latency_ms = out.latency_ms;
        r.steps_run = out.steps_run;
        if let Some((i, op, fault)) = out.fault {
            r.outcome = Outcome::Fail;
            r.observed = fault.observed();
            r.step = Some(i);
            r.op = Some(op);
            r.error = Some(fault.to_string());
        }
        self.scoped = None;
        self.receipts.push(r);
    }

    pub async fn run_feature(&mut self, feature: &Feature) {
        let started = now_ms();
        let identity_label = match (feature.identity, self.scoped.is_some()) {
            (IdentityKind::Admin, _) => "admin",
            (IdentityKind::Scoped, true) => "scoped",
            (IdentityKind::Scoped, false) => "admin-fallback",
        };
        if !feature.enabled {
            let mut r = self.receipt(feature, "exercise", Outcome::Off, Outcome::Off, identity_label, started);
            r.error = Some("configured off in the suite".into());
            self.receipts.push(r);
            return;
        }
        if let Some(need) = &feature.needs {
            let mut r = self.receipt(feature, "exercise", Outcome::Blocked, Outcome::Blocked, identity_label, started);
            r.error = Some(format!("needs {need}"));
            if r.blocker.is_none() {
                r.blocker = Some("external-dependency".into());
            }
            self.receipts.push(r);
            return;
        }
        if let Some(b) = feature.blocked.as_ref().filter(|b| b.skip) {
            let mut r = self.receipt(feature, "exercise", Outcome::Blocked, Outcome::Blocked, identity_label, started);
            r.error = Some(b.reason.clone());
            self.receipts.push(r);
            return;
        }
        let session = match feature.identity {
            IdentityKind::Admin => self.admin,
            IdentityKind::Scoped => self.scoped.as_ref().unwrap_or(self.admin),
        };
        let mut vars = self.base_vars(&feature.id);
        let out = self.run_steps(Some(session), &feature.steps, &mut vars).await;
        let success = if feature.observe { Outcome::Found } else { Outcome::Pass };
        let mut r = self.receipt(feature, "exercise", success, success, identity_label, started);
        r.latency_ms = out.latency_ms;
        r.steps_run = out.steps_run;
        if let Some((i, op, fault)) = out.fault {
            let observed = fault.observed();
            r.observed = observed;
            r.outcome = if feature.blocked.is_some() { Outcome::Blocked } else { observed };
            r.step = Some(i);
            r.op = Some(op);
            r.status = fault.status();
            r.error = Some(fault.to_string());
        } else if let Some(b) = &feature.blocked {
            r.error = Some(format!("passed although declared blocked by {}: the block may be cleared", b.by));
        }
        self.receipts.push(r);
        if !feature.teardown.is_empty() {
            let t_started = now_ms();
            let td = self.run_steps(Some(session), &feature.teardown, &mut vars).await;
            let mut t = self.receipt(feature, "teardown", Outcome::Pass, Outcome::Pass, identity_label, t_started);
            t.latency_ms = td.latency_ms;
            t.steps_run = td.steps_run;
            if let Some((i, op, fault)) = td.fault {
                t.outcome = Outcome::Fail;
                t.observed = fault.observed();
                t.step = Some(i);
                t.op = Some(op);
                t.status = fault.status();
                t.error = Some(fault.to_string());
            }
            self.receipts.push(t);
        }
    }

    pub async fn residue(&mut self, probes: &[ResidueProbe]) {
        let meta = harness_feature("residue");
        for probe in probes {
            let started = now_ms();
            let vars = self.base_vars("residue");
            let mut r = self.receipt(&meta, "residue", Outcome::Pass, Outcome::Pass, "admin", started);
            r.op = Some(probe.op.clone());
            let body = match render(&probe.body, &vars) {
                Ok(b) => b,
                Err(f) => {
                    r.outcome = Outcome::Fail;
                    r.error = Some(f.to_string());
                    self.receipts.push(r);
                    continue;
                }
            };
            match self.client.call(Some(self.admin), &probe.op, body, None).await {
                Ok(out) if out.ok() => {
                    r.status = Some(out.status);
                    r.latency_ms = out.latency_ms;
                    let left: Vec<String> = out
                        .body
                        .pointer(&probe.list)
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(|e| match e {
                                    Value::String(s) => Some(s.clone()),
                                    other => other.pointer(&probe.name).and_then(Value::as_str).map(str::to_string),
                                })
                                .filter(|n| n.starts_with(&self.root))
                                .collect()
                        })
                        .unwrap_or_default();
                    if !left.is_empty() {
                        r.outcome = Outcome::Fail;
                        r.observed = Outcome::Fail;
                        r.error = Some(truncate(&format!("{} left under {}: {}", left.len(), self.root, left.join(", ")), 400));
                    }
                }
                Ok(out) => {
                    r.status = Some(out.status);
                    r.outcome = classify(out.status, &out.body);
                    r.observed = r.outcome;
                    r.error = Some(body_text(&out.body));
                }
                Err(e) => {
                    r.outcome = Outcome::Blind;
                    r.observed = Outcome::Blind;
                    r.error = Some(truncate(&e.to_string(), 400));
                }
            }
            self.receipts.push(r);
        }
    }

    #[must_use]
    pub fn receipts(&self) -> &[Receipt] {
        &self.receipts
    }
}

fn harness_feature(id: &str) -> Feature {
    Feature {
        id: id.into(),
        area: "harness".into(),
        title: None,
        ops: Vec::new(),
        services: Vec::new(),
        console: Vec::new(),
        identity: IdentityKind::Admin,
        observe: false,
        enabled: true,
        blocked: None,
        needs: None,
        steps: Vec::new(),
        teardown: Vec::new(),
    }
}

fn step(op: &str, body: Value, save: &[(&str, &str)]) -> Step {
    Step {
        op: op.into(),
        body,
        expect: Expect::Ok,
        error_contains: None,
        save: save.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect(),
        check: BTreeMap::new(),
        non_empty: Vec::new(),
        unauthenticated: false,
    }
}

fn step_any(op: &str, body: Value) -> Step {
    let mut s = step(op, body, &[]);
    s.expect = Expect::Any;
    s
}

fn judge(step: &Step, out: &CallOutcome, vars: &mut BTreeMap<String, Value>) -> Result<(), StepFault> {
    match (step.expect, out.ok()) {
        (Expect::Any, _) => {}
        (Expect::Ok, false) => {
            return Err(StepFault::Call { op: step.op.clone(), status: Some(out.status), observed: classify(out.status, &out.body), detail: body_text(&out.body) });
        }
        (Expect::Error, true) => {
            return Err(StepFault::Expectation { op: step.op.clone(), status: out.status, detail: "succeeded where an error was expected".into() });
        }
        (Expect::Error, false) => {
            if let Some(needle) = &step.error_contains {
                let text = out.body.to_string();
                if !text.contains(needle.as_str()) {
                    return Err(StepFault::Expectation { op: step.op.clone(), status: out.status, detail: format!("error lacks '{needle}': {}", body_text(&out.body)) });
                }
            }
            return Ok(());
        }
        (Expect::Ok, true) => {}
    }
    for (raw, expected) in &step.check {
        let pointer = render_pointer(raw, vars)?;
        let want = render(expected, vars)?;
        let got = out.body.pointer(&pointer);
        let held = match (&want, got) {
            (Value::String(w), Some(g)) if w == "*" => !g.is_null(),
            (_, Some(g)) => *g == want || g.as_str().is_some_and(|gs| Some(gs) == want.as_str()),
            (_, None) => false,
        };
        if !held {
            return Err(StepFault::Expectation {
                op: step.op.clone(),
                status: out.status,
                detail: format!("{pointer} expected {} got {}", truncate(&want.to_string(), 80), got.map_or_else(|| "nothing".to_string(), |g| truncate(&g.to_string(), 80))),
            });
        }
    }
    for raw in &step.non_empty {
        let pointer = render_pointer(raw, vars)?;
        let present = match out.body.pointer(&pointer) {
            None | Some(Value::Null) => false,
            Some(Value::String(s)) => !s.is_empty(),
            Some(Value::Array(a)) => !a.is_empty(),
            Some(Value::Object(o)) => !o.is_empty(),
            Some(_) => true,
        };
        if !present {
            return Err(StepFault::Expectation { op: step.op.clone(), status: out.status, detail: format!("{pointer} is empty") });
        }
    }
    for (var, raw) in &step.save {
        let pointer = render_pointer(raw, vars)?;
        let v = if pointer.is_empty() { Some(&out.body) } else { out.body.pointer(&pointer) };
        match v {
            Some(v) => {
                vars.insert(var.clone(), v.clone());
            }
            None => {
                return Err(StepFault::Expectation { op: step.op.clone(), status: out.status, detail: format!("nothing at {pointer} to save as {var}") });
            }
        }
    }
    Ok(())
}

pub fn load_suite(path: &Path) -> Result<Suite, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let suite: Suite = serde_yaml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut seen = std::collections::BTreeSet::new();
    for f in &suite.features {
        if !seen.insert(f.id.clone()) {
            return Err(format!("feature id '{}' appears twice", f.id));
        }
    }
    Ok(suite)
}

pub fn write_receipts(dir: &Path, run_id: &str, receipts: &[Receipt]) -> Result<(PathBuf, Option<PathBuf>), String> {
    write_rows(
        dir,
        &format!("receipts-{run_id}"),
        receipts,
        "run_id:'VARCHAR',feature:'VARCHAR',area:'VARCHAR',phase:'VARCHAR',outcome:'VARCHAR',observed:'VARCHAR',blocker:'VARCHAR',identity:'VARCHAR',step:'INTEGER',op:'VARCHAR',status:'INTEGER',latency_ms:'BIGINT',steps_run:'INTEGER',error:'VARCHAR',started_at_ms:'BIGINT'",
    )
}

pub fn write_rows<T: Serialize>(dir: &Path, stem: &str, rows: &[T], columns: &str) -> Result<(PathBuf, Option<PathBuf>), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let jsonl = dir.join(format!("{stem}.jsonl"));
    let mut f = std::fs::File::create(&jsonl).map_err(|e| format!("{}: {e}", jsonl.display()))?;
    for r in rows {
        let line = serde_json::to_string(r).map_err(|e| e.to_string())?;
        writeln!(f, "{line}").map_err(|e| e.to_string())?;
    }
    drop(f);
    let parquet = dir.join(format!("{stem}.parquet"));
    let sql = format!(
        "copy (select * from read_json('{}', format='newline_delimited', columns={{{columns}}})) to '{}' (format parquet, compression zstd)",
        jsonl.display(),
        parquet.display()
    );
    let status = std::process::Command::new("duckdb").arg("-c").arg(sql).stdout(std::process::Stdio::null()).status();
    match status {
        Ok(s) if s.success() => Ok((jsonl, Some(parquet))),
        _ => Ok((jsonl, None)),
    }
}

pub fn tally(receipts: &[Receipt]) -> BTreeMap<String, usize> {
    let mut t = BTreeMap::new();
    for r in receipts.iter().filter(|r| r.phase == "exercise") {
        *t.entry(r.outcome.to_string()).or_insert(0) += 1;
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars() -> BTreeMap<String, Value> {
        let mut v = BTreeMap::new();
        v.insert("dir".into(), Value::String("/q/r1/f".into()));
        v.insert("n".into(), serde_json::json!(3));
        v
    }

    #[test]
    fn render_substitutes_whole_and_embedded_vars() {
        let v = vars();
        assert_eq!(render(&serde_json::json!("${n}"), &v).unwrap(), serde_json::json!(3));
        assert_eq!(render(&serde_json::json!("${dir}/s"), &v).unwrap(), serde_json::json!("/q/r1/f/s"));
        assert_eq!(render(&serde_json::json!({"a": ["x${n}"]}), &v).unwrap(), serde_json::json!({"a": ["x3"]}));
    }

    #[test]
    fn a_pointer_escapes_slashes_in_substituted_names() {
        let v = vars();
        assert_eq!(render_pointer("/${dir}/s", &v).unwrap(), "/~1q~1r1~1f/s");
        let body = serde_json::json!({"/q/r1/f": "v"});
        assert_eq!(body.pointer(&render_pointer("/${dir}", &v).unwrap()), Some(&serde_json::json!("v")));
    }

    #[test]
    fn render_refuses_an_unbound_var() {
        assert!(matches!(render(&serde_json::json!("${nope}"), &vars()), Err(StepFault::Unbound(_))));
        assert!(matches!(render(&serde_json::json!("a${nope}b"), &vars()), Err(StepFault::Unbound(_))));
    }

    #[test]
    fn scope_guard_refuses_names_outside_the_root() {
        let root = "/qualify/r1";
        assert!(within_root(&serde_json::json!({"name": "/qualify/r1/x"}), root).is_ok());
        assert!(within_root(&serde_json::json!({"name": "/prod/x"}), root).is_err());
        assert!(within_root(&serde_json::json!({"name": "/qualify/r1/x", "target-name": "/other"}), root).is_err());
        assert!(within_root(&serde_json::json!({"value": "x"}), root).is_err());
        assert!(within_root(&serde_json::json!({"name": "/qualify/r10/x"}), root).is_err());
    }

    #[test]
    fn classify_separates_refused_blind_and_fail() {
        assert_eq!(classify(403, &Value::Null), Outcome::Refused);
        assert_eq!(classify(400, &serde_json::json!("Unauthorized access")), Outcome::Refused);
        assert_eq!(classify(503, &Value::Null), Outcome::Blind);
        assert_eq!(classify(400, &serde_json::json!("bad input")), Outcome::Fail);
    }

    #[test]
    fn judge_checks_saves_and_expectations() {
        let mut v = vars();
        let mut s = step("get-secret-value", Value::Null, &[("got", "/x")]);
        s.check.insert("/x".into(), serde_json::json!("${dir}"));
        let ok = CallOutcome { status: 200, body: serde_json::json!({"x": "/q/r1/f"}), latency_ms: 1 };
        assert!(judge(&s, &ok, &mut v).is_ok());
        assert_eq!(v.get("got"), Some(&serde_json::json!("/q/r1/f")));
        let bad = CallOutcome { status: 200, body: serde_json::json!({"x": "other"}), latency_ms: 1 };
        assert!(judge(&s, &bad, &mut v).is_err());
        let mut e = step("describe-item", Value::Null, &[]);
        e.expect = Expect::Error;
        assert!(judge(&e, &ok, &mut v).is_err());
        let notfound = CallOutcome { status: 404, body: serde_json::json!("item not found"), latency_ms: 1 };
        assert!(judge(&e, &notfound, &mut v).is_ok());
    }

    #[test]
    fn a_blocked_feature_is_never_counted_as_pass() {
        let r = Receipt {
            run_id: "r".into(),
            feature: "f".into(),
            area: "a".into(),
            phase: "exercise".into(),
            outcome: Outcome::Blocked,
            observed: Outcome::Fail,
            blocker: Some("X-1".into()),
            identity: "scoped".into(),
            step: None,
            op: None,
            status: None,
            latency_ms: 0,
            steps_run: 0,
            error: None,
            started_at_ms: 0,
        };
        let t = tally(&[r]);
        assert_eq!(t.get("blocked"), Some(&1));
        assert_eq!(t.get("pass"), None);
    }

    #[test]
    fn suite_yaml_rejects_unknown_fields_and_duplicate_ids() {
        let bad: Result<Suite, _> = serde_yaml::from_str("prefix: /q\nfeatures:\n  - id: a\n    area: x\n    bogus: 1\n");
        assert!(bad.is_err());
        let dir = std::env::temp_dir().join(format!("qsuite-{}", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("s.yaml");
        std::fs::write(&p, "prefix: /q\nfeatures:\n  - {id: a, area: x}\n  - {id: a, area: y}\n").unwrap();
        assert!(load_suite(&p).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
