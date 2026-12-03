use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::page;
use crate::qualify::{now_ms, write_rows, yes, Outcome};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChecksFile {
    pub checks: Vec<Check>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    LokiCount,
    PromValue,
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::LokiCount => "loki_count",
            Self::PromValue => "prom_value",
        })
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Eq,
    Le,
    Ge,
    Lt,
    Gt,
}

impl Op {
    #[must_use]
    pub fn holds(self, observed: f64, value: f64) -> bool {
        match self {
            Self::Eq => (observed - value).abs() < f64::EPSILON,
            Self::Le => observed <= value,
            Self::Ge => observed >= value,
            Self::Lt => observed < value,
            Self::Gt => observed > value,
        }
    }
}

impl fmt::Display for Op {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Eq => "eq",
            Self::Le => "le",
            Self::Ge => "ge",
            Self::Lt => "lt",
            Self::Gt => "gt",
        })
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    pub op: Op,
    pub value: f64,
}

impl fmt::Display for Expect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.op, self.value)
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Reduce {
    #[default]
    Sum,
    First,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub id: String,
    pub request: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    pub kind: Kind,
    pub tab: String,
    #[serde(default)]
    pub datasource: Option<String>,
    pub query: String,
    #[serde(default)]
    pub window: Option<String>,
    #[serde(default)]
    pub reduce: Option<Reduce>,
    pub expect: Expect,
}

impl Check {
    #[must_use]
    pub fn executed_query(&self) -> String {
        match (self.kind, &self.window) {
            (Kind::LokiCount, Some(w)) => format!("sum(count_over_time({} [{w}]))", self.query),
            _ => self.query.clone(),
        }
    }

    fn api_path(&self) -> &'static str {
        match self.kind {
            Kind::LokiCount => "/loki/api/v1/query",
            Kind::PromValue => "/api/v1/query",
        }
    }

    fn datasource_type(&self) -> &'static str {
        match self.kind {
            Kind::LokiCount => "loki",
            Kind::PromValue => "prometheus",
        }
    }
}

fn valid_window(w: &str) -> bool {
    let Some(unit) = w.chars().last() else { return false };
    let digits = &w[..w.len() - unit.len_utf8()];
    matches!(unit, 's' | 'm' | 'h' | 'd' | 'w')
        && !digits.is_empty()
        && digits.chars().all(|c| c.is_ascii_digit())
        && digits.trim_start_matches('0') != ""
}

pub fn validate(file: &ChecksFile) -> Result<(), String> {
    let mut seen = std::collections::BTreeSet::new();
    for c in &file.checks {
        let blank = |field: &str, v: &str| -> Result<(), String> {
            if v.trim().is_empty() { Err(format!("check '{}': {field} is empty", c.id)) } else { Ok(()) }
        };
        blank("id", &c.id)?;
        blank("request", &c.request)?;
        blank("tab", &c.tab)?;
        blank("query", &c.query)?;
        if !seen.insert(c.id.clone()) {
            return Err(format!("check id '{}' appears twice", c.id));
        }
        if !c.expect.value.is_finite() {
            return Err(format!("check '{}': expect.value must be a finite number", c.id));
        }
        match c.kind {
            Kind::LokiCount => {
                let w = c.window.as_deref().ok_or_else(|| format!("check '{}': loki_count needs a window", c.id))?;
                if !valid_window(w) {
                    return Err(format!("check '{}': window '{w}' is not a duration like 15m", c.id));
                }
                if c.reduce.is_some() {
                    return Err(format!("check '{}': reduce applies to prom_value only", c.id));
                }
            }
            Kind::PromValue => {
                if c.window.is_some() {
                    return Err(format!("check '{}': prom_value takes no window; put the range inside the PromQL", c.id));
                }
            }
        }
    }
    Ok(())
}

pub fn load_checks(path: &Path) -> Result<ChecksFile, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let file: ChecksFile = serde_yaml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    validate(&file)?;
    Ok(file)
}

#[must_use]
pub fn program(check: &Check) -> String {
    let lit = |v: &Value| v.to_string();
    let params = serde_json::json!({ "query": check.executed_query() });
    let name = check.datasource.as_ref().map_or(Value::Null, |n| Value::String(n.clone()));
    format!(
        r"(async () => {{
  const TYPE = {ty}; const NAME = {name}; const PATH = {path}; const PARAMS = {params};
  const ctl = new AbortController();
  const timer = setTimeout(() => ctl.abort(), 45000);
  const opts = {{ credentials: 'same-origin', signal: ctl.signal, headers: {{ Accept: 'application/json' }} }};
  try {{
    const dr = await fetch('/api/datasources', opts);
    if (!dr.ok) return JSON.stringify({{ error: 'datasources answered ' + dr.status }});
    const all = await dr.json();
    let pick = all.filter(d => d.type === TYPE && (NAME === null || d.name === NAME || d.uid === NAME));
    if (pick.length > 1 && NAME === null) {{ const def = pick.filter(d => d.isDefault); if (def.length === 1) pick = def; }}
    if (pick.length !== 1) return JSON.stringify({{ error: pick.length + ' ' + TYPE + ' datasources match: ' + pick.map(d => d.name).join(', ') }});
    const url = '/api/datasources/proxy/uid/' + encodeURIComponent(pick[0].uid) + PATH + '?' + new URLSearchParams(PARAMS);
    const r = await fetch(url, opts);
    return JSON.stringify({{ datasource: pick[0].name, status: r.status, body: await r.text() }});
  }} catch (e) {{
    return JSON.stringify({{ error: (e && e.name === 'AbortError') ? 'timeout after 45s' : String(e) }});
  }} finally {{
    clearTimeout(timer);
  }}
}})()",
        ty = lit(&Value::String(check.datasource_type().into())),
        name = lit(&name),
        path = lit(&Value::String(check.api_path().into())),
        params = lit(&params),
    )
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub datasource: Option<String>,
    pub value: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Blind {
    pub datasource: Option<String>,
    pub detail: String,
}

fn sample(v: &Value) -> Result<f64, String> {
    let raw = v.get(1).ok_or("a sample carries no value")?;
    let n = match raw {
        Value::String(s) => s.parse::<f64>().map_err(|_| format!("sample value '{s}' is not a number"))?,
        Value::Number(n) => n.as_f64().ok_or("sample value is not a number")?,
        _ => return Err("sample value is not a number".into()),
    };
    if n.is_finite() { Ok(n) } else { Err(format!("sample value {n} is not finite")) }
}

pub fn read_answer(kind: Kind, reduce: Reduce, answer: &str) -> Result<Reading, Blind> {
    let blind = |ds: Option<String>, d: String| Blind { datasource: ds, detail: d };
    let envelope: Value = serde_json::from_str(answer.trim()).map_err(|_| blind(None, "the tab answered with something that is not JSON".into()))?;
    if let Some(e) = envelope.get("error") {
        return Err(blind(None, e.as_str().map_or_else(|| e.to_string(), str::to_string)));
    }
    let ds = envelope.get("datasource").and_then(Value::as_str).map(str::to_string);
    let status = envelope.get("status").and_then(Value::as_u64).ok_or_else(|| blind(ds.clone(), "the tab answer carries no HTTP status".into()))?;
    let text = envelope.get("body").and_then(Value::as_str).unwrap_or_default();
    if status != 200 {
        let head: String = text.chars().take(200).collect();
        return Err(blind(ds, format!("query answered HTTP {status}: {head}")));
    }
    let body: Value = serde_json::from_str(text).map_err(|_| blind(ds.clone(), "query answered 200 with a body that is not JSON".into()))?;
    if body.get("status").and_then(Value::as_str) != Some("success") {
        return Err(blind(ds, format!("query status is not success: {}", body.get("error").map_or_else(|| "no status".to_string(), Value::to_string))));
    }
    let data = body.get("data").ok_or_else(|| blind(ds.clone(), "success answer carries no data".into()))?;
    let result_type = data.get("resultType").and_then(Value::as_str).unwrap_or_default();
    let result = data.get("result").ok_or_else(|| blind(ds.clone(), "success answer carries no result".into()))?;
    let value = match result_type {
        "scalar" => sample(result).map_err(|d| blind(ds.clone(), d))?,
        "vector" => {
            let items = result.as_array().ok_or_else(|| blind(ds.clone(), "vector result is not a list".into()))?;
            if items.is_empty() {
                match kind {
                    Kind::LokiCount => 0.0,
                    Kind::PromValue => return Err(blind(ds, "the query returned no samples".into())),
                }
            } else {
                let values = items
                    .iter()
                    .map(|i| i.get("value").ok_or("a vector item carries no value".to_string()).and_then(sample))
                    .collect::<Result<Vec<f64>, String>>()
                    .map_err(|d| blind(ds.clone(), d))?;
                match reduce {
                    Reduce::Sum => values.iter().sum(),
                    Reduce::First => values[0],
                }
            }
        }
        other => return Err(blind(ds, format!("result type '{other}' is not a vector or scalar"))),
    };
    Ok(Reading { datasource: ds, value })
}

#[derive(Debug, Clone, Serialize)]
pub struct Receipt {
    pub run_id: String,
    pub id: String,
    pub request: String,
    pub kind: Kind,
    pub datasource: Option<String>,
    pub query: String,
    pub window: Option<String>,
    pub observed: Option<f64>,
    pub expected: String,
    pub outcome: Outcome,
    pub detail: Option<String>,
    pub ts: String,
}

pub const RECEIPT_COLUMNS: &str = "run_id:'VARCHAR',id:'VARCHAR',request:'VARCHAR',kind:'VARCHAR',datasource:'VARCHAR',query:'VARCHAR',\"window\":'VARCHAR',observed:'DOUBLE',expected:'VARCHAR',outcome:'VARCHAR',detail:'VARCHAR',ts:'VARCHAR'";

#[must_use]
pub fn judge(check: &Check, answer: Option<Result<String, String>>, run_id: &str, ts: String) -> Receipt {
    let mut r = Receipt {
        run_id: run_id.to_string(),
        id: check.id.clone(),
        request: check.request.clone(),
        kind: check.kind,
        datasource: None,
        query: check.executed_query(),
        window: check.window.clone(),
        observed: None,
        expected: check.expect.to_string(),
        outcome: Outcome::Off,
        detail: None,
        ts,
    };
    let Some(answer) = answer else { return r };
    match answer.map_err(|d| Blind { datasource: None, detail: d }).and_then(|a| read_answer(check.kind, check.reduce.unwrap_or_default(), &a)) {
        Ok(reading) => {
            r.datasource = reading.datasource;
            r.observed = Some(reading.value);
            r.outcome = if check.expect.op.holds(reading.value, check.expect.value) { Outcome::Pass } else { Outcome::Fail };
        }
        Err(b) => {
            r.datasource = b.datasource;
            r.detail = Some(b.detail);
            r.outcome = Outcome::Blind;
        }
    }
    r
}

pub async fn run(cdp: &str, checks: &ChecksFile, only: &[String], run_id: &str) -> Vec<Receipt> {
    let mut out = Vec::new();
    for check in checks.checks.iter().filter(|c| only.is_empty() || only.contains(&c.id)) {
        let answer = if check.enabled {
            Some(page::evaluate_in_tab(cdp, &check.tab, &program(check)).await.map_err(|e| e.to_string()))
        } else {
            None
        };
        out.push(judge(check, answer, run_id, utc_now()));
    }
    out
}

#[must_use]
pub fn exit_code(receipts: &[Receipt]) -> u8 {
    if receipts.iter().any(|r| r.outcome == Outcome::Blind) {
        2
    } else if receipts.iter().any(|r| r.outcome == Outcome::Fail) {
        1
    } else {
        0
    }
}

#[must_use]
pub fn table(receipts: &[Receipt]) -> String {
    receipts
        .iter()
        .map(|r| {
            let observed = r.observed.map_or_else(|| "-".to_string(), |v| v.to_string());
            let tail = r.detail.as_deref().map(|d| format!("  ({d})")).unwrap_or_default();
            format!("{:6} {:12} {:32} observed={:<8} expect={}{}", r.outcome, r.request, r.id, observed, r.expected, tail)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn write_receipts(dir: &Path, run_id: &str, receipts: &[Receipt]) -> Result<(PathBuf, Option<PathBuf>), String> {
    write_rows(dir, &format!("verify-{run_id}"), receipts, RECEIPT_COLUMNS)
}

#[must_use]
pub fn new_run_id() -> String {
    format!("v{}", now_ms() / 1000)
}

#[must_use]
pub fn utc_now() -> String {
    iso_utc(now_ms())
}

#[must_use]
pub fn iso_utc(ms: u64) -> String {
    let secs = ms / 1000;
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, (rem % 3600) / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOKI: &str = "checks:\n  - id: a\n    request: CUST-1\n    kind: loki_count\n    tab: grafana\n    query: '{x=\"y\"} |= \"z\"'\n    window: 15m\n    expect: {op: eq, value: 0}\n";

    fn parse(text: &str) -> Result<ChecksFile, String> {
        let f: ChecksFile = serde_yaml::from_str(text).map_err(|e| e.to_string())?;
        validate(&f)?;
        Ok(f)
    }

    fn loki_check() -> Check {
        parse(LOKI).unwrap().checks.remove(0)
    }

    fn answer(status: u16, body: &str) -> String {
        serde_json::json!({"datasource": "Loki", "status": status, "body": body}).to_string()
    }

    const EMPTY_VECTOR: &str = r#"{"status":"success","data":{"resultType":"vector","result":[]}}"#;

    #[test]
    fn a_check_parses_and_enabled_defaults_to_true() {
        let c = loki_check();
        assert!(c.enabled);
        assert_eq!(c.kind, Kind::LokiCount);
        assert_eq!(c.executed_query(), "sum(count_over_time({x=\"y\"} |= \"z\" [15m]))");
    }

    #[test]
    fn unknown_keys_are_refused_at_every_level() {
        assert!(parse(&LOKI.replace("    window: 15m\n", "    window: 15m\n    bogus: 1\n")).is_err());
        assert!(parse(&LOKI.replace("{op: eq, value: 0}", "{op: eq, value: 0, slack: 1}")).is_err());
        assert!(parse(&format!("{LOKI}extra: 1\n")).is_err());
        assert!(parse(&LOKI.replace("kind: loki_count", "kind: loki_rate")).is_err());
        assert!(parse(&LOKI.replace("op: eq", "op: ne")).is_err());
    }

    #[test]
    fn validation_refuses_misdeclared_checks() {
        assert!(parse(&LOKI.replace("    window: 15m\n", "")).is_err());
        assert!(parse(&LOKI.replace("window: 15m", "window: fifteen")).is_err());
        assert!(parse(&LOKI.replace("window: 15m", "window: 0m")).is_err());
        assert!(parse(&LOKI.replace("kind: loki_count", "kind: prom_value")).is_err());
        assert!(parse(&LOKI.replace("tab: grafana", "tab: ''")).is_err());
        let twice = format!("{LOKI}{}", LOKI.trim_start_matches("checks:\n"));
        assert!(parse(&twice).is_err());
        let prom = LOKI.replace("kind: loki_count", "kind: prom_value").replace("    window: 15m\n", "    reduce: first\n");
        assert!(parse(&prom).is_ok());
    }

    #[test]
    fn comparison_ops_hold_exactly_where_they_should() {
        let cases = [
            (Op::Eq, 0.0, 0.0, true), (Op::Eq, 1.0, 0.0, false),
            (Op::Le, 0.0, 0.0, true), (Op::Le, 1.0, 0.0, false),
            (Op::Ge, 0.0, 0.0, true), (Op::Ge, -1.0, 0.0, false),
            (Op::Lt, 0.0, 0.0, false), (Op::Lt, -1.0, 0.0, true),
            (Op::Gt, 0.0, 0.0, false), (Op::Gt, 1.0, 0.0, true),
        ];
        for (op, observed, value, want) in cases {
            assert_eq!(op.holds(observed, value), want, "{op} {observed} {value}");
        }
    }

    #[test]
    fn a_successful_empty_vector_is_zero_for_loki_only() {
        let r = read_answer(Kind::LokiCount, Reduce::Sum, &answer(200, EMPTY_VECTOR)).unwrap();
        assert!(r.value.abs() < f64::EPSILON);
        assert!(read_answer(Kind::PromValue, Reduce::Sum, &answer(200, EMPTY_VECTOR)).is_err());
    }

    #[test]
    fn samples_are_summed_or_first() {
        let body = r#"{"status":"success","data":{"resultType":"vector","result":[{"metric":{},"value":[1,"12"]},{"metric":{},"value":[1,"3"]}]}}"#;
        let sum = read_answer(Kind::PromValue, Reduce::Sum, &answer(200, body)).unwrap().value;
        let first = read_answer(Kind::PromValue, Reduce::First, &answer(200, body)).unwrap().value;
        assert!((sum - 15.0).abs() < f64::EPSILON);
        assert!((first - 12.0).abs() < f64::EPSILON);
    }

    #[test]
    fn nothing_unread_is_ever_zero() {
        let blinds = [
            "not json".to_string(),
            serde_json::json!({"error": "timeout after 45s"}).to_string(),
            serde_json::json!({"error": "0 loki datasources match: "}).to_string(),
            answer(502, "bad gateway"),
            answer(401, r#"{"message":"Unauthorized"}"#),
            answer(200, "<html>login</html>"),
            answer(200, r#"{"status":"error","error":"parse error"}"#),
            answer(200, r#"{"status":"success"}"#),
            answer(200, r#"{"status":"success","data":{"resultType":"streams","result":[]}}"#),
            answer(200, r#"{"status":"success","data":{"resultType":"vector","result":[{"value":[1,"NaN"]}]}}"#),
            serde_json::json!({"status": 200}).to_string(),
        ];
        let check = loki_check();
        for a in blinds {
            assert!(read_answer(Kind::LokiCount, Reduce::Sum, &a).is_err(), "read as a value: {a}");
            let r = judge(&check, Some(Ok(a.clone())), "t", String::new());
            assert_eq!(r.outcome, Outcome::Blind, "{a}");
            assert_eq!(r.observed, None, "{a}");
        }
        let r = judge(&check, Some(Err("no open tab matches 'grafana'".into())), "t", String::new());
        assert_eq!(r.outcome, Outcome::Blind);
        assert_eq!(r.observed, None);
    }

    #[test]
    fn judge_classifies_pass_fail_and_off() {
        let check = loki_check();
        let hit = r#"{"status":"success","data":{"resultType":"vector","result":[{"metric":{},"value":[1,"17"]}]}}"#;
        assert_eq!(judge(&check, Some(Ok(answer(200, EMPTY_VECTOR))), "t", String::new()).outcome, Outcome::Pass);
        let fail = judge(&check, Some(Ok(answer(200, hit))), "t", String::new());
        assert_eq!(fail.outcome, Outcome::Fail);
        assert_eq!(fail.observed, Some(17.0));
        let mut off = check.clone();
        off.enabled = false;
        let r = judge(&off, None, "t", String::new());
        assert_eq!(r.outcome, Outcome::Off);
        assert_eq!(r.observed, None);
    }

    #[test]
    fn exit_code_follows_the_keyway_convention() {
        let check = loki_check();
        let pass = judge(&check, Some(Ok(answer(200, EMPTY_VECTOR))), "t", String::new());
        let off = judge(&check, None, "t", String::new());
        let fail = judge(&check, Some(Ok(answer(200, r#"{"status":"success","data":{"resultType":"vector","result":[{"value":[1,"2"]}]}}"#))), "t", String::new());
        let blind = judge(&check, Some(Err("x".into())), "t", String::new());
        assert_eq!(exit_code(&[pass.clone(), off.clone()]), 0);
        assert_eq!(exit_code(&[pass.clone(), fail.clone()]), 1);
        assert_eq!(exit_code(&[fail, blind, pass]), 2);
        assert_eq!(exit_code(&[off]), 0);
    }

    #[test]
    fn the_program_embeds_the_query_as_a_literal() {
        let p = program(&loki_check());
        assert!(p.contains(r#""query":"sum(count_over_time({x=\"y\"} |= \"z\" [15m]))""#));
        assert!(p.contains(r#""/loki/api/v1/query""#));
        assert!(!p.contains('@'));
    }

    #[test]
    fn utc_timestamps_are_civil() {
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_utc(1_796_256_000_000), "2026-12-03T00:00:00Z");
        assert_eq!(iso_utc(951_782_400_000), "2000-02-29T00:00:00Z");
    }
}
