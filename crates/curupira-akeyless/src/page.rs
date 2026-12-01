use futures_util::{SinkExt as _, StreamExt as _};
use serde::Deserialize;
use serde_json::Value;
use tokio_tungstenite::tungstenite::Message;

use crate::client::Credential;
use crate::error::{AkeylessError, Result};

#[derive(Deserialize)]
struct Target {
    #[serde(rename = "type")]
    kind: String,
    url: String,
    #[serde(rename = "webSocketDebuggerUrl")]
    ws: Option<String>,
}

fn page_err(detail: impl Into<String>) -> AkeylessError {
    AkeylessError::Page { detail: detail.into() }
}

pub async fn evaluate_in_tab(cdp: &str, url_contains: &str, expression: &str) -> Result<String> {
    let list = format!("{}/json/list", cdp.trim_end_matches('/'));
    let targets: Vec<Target> = reqwest::get(&list)
        .await
        .map_err(|e| page_err(format!("{list}: {}", e.without_url())))?
        .json()
        .await
        .map_err(|e| page_err(format!("{list}: {}", e.without_url())))?;
    let mut matching = targets.into_iter().filter(|t| t.kind == "page" && t.url.contains(url_contains));
    let target = matching.next().ok_or_else(|| page_err(format!("no open tab matches '{url_contains}'")))?;
    if matching.next().is_some() {
        return Err(page_err(format!("more than one tab matches '{url_contains}'; refusing to guess")));
    }
    let ws_url = target.ws.ok_or_else(|| page_err("the tab exposes no debugger socket"))?;
    let (mut ws, _) = tokio_tungstenite::connect_async(ws_url.as_str())
        .await
        .map_err(|e| page_err(format!("debugger socket: {e}")))?;
    let request = serde_json::json!({
        "id": 1,
        "method": "Runtime.evaluate",
        "params": {"expression": expression, "awaitPromise": true, "returnByValue": true, "timeout": 55_000}
    });
    ws.send(Message::Text(request.to_string().into()))
        .await
        .map_err(|e| page_err(format!("send: {e}")))?;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let next = tokio::time::timeout_at(deadline, ws.next())
            .await
            .map_err(|_| page_err("the page did not answer within 60s"))?;
        let Some(frame) = next else {
            return Err(page_err("the debugger socket closed before the answer"));
        };
        let frame = frame.map_err(|e| page_err(format!("receive: {e}")))?;
        let Message::Text(text) = frame else { continue };
        let Ok(msg) = serde_json::from_str::<Value>(text.as_str()) else { continue };
        if msg.get("id").and_then(Value::as_i64) != Some(1) {
            continue;
        }
        let _ = ws.close(None).await;
        if let Some(ex) = msg.pointer("/result/exceptionDetails") {
            let what = ex
                .pointer("/exception/description")
                .and_then(Value::as_str)
                .or_else(|| ex.get("text").and_then(Value::as_str))
                .unwrap_or("exception");
            return Err(page_err(what.lines().next().unwrap_or("exception").to_string()));
        }
        if let Some(err) = msg.get("error") {
            return Err(page_err(err.to_string()));
        }
        return match msg.pointer("/result/result/value") {
            Some(Value::String(s)) => Ok(s.clone()),
            Some(other) => Ok(other.to_string()),
            None => Err(page_err("the expression returned no value")),
        };
    }
}

pub fn credential_from_json(text: &str) -> Result<Credential> {
    let v: Value = serde_json::from_str(text.trim()).map_err(|_| page_err("the page answered with something that is not a JSON credential"))?;
    let field = |k: &str| v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    match (field("access_id"), field("access_key"), field("admin_email"), field("admin_password")) {
        (Some(access_id), Some(access_key), None, None) => Ok(Credential::AccessKey { access_id, access_key }),
        (None, None, Some(admin_email), Some(admin_password)) => Ok(Credential::Password { admin_email, admin_password }),
        _ => Err(page_err("the page credential must carry exactly access_id+access_key or admin_email+admin_password")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_credential_has_exactly_one_shape() {
        assert!(matches!(credential_from_json(r#"{"access_id":"p-1","access_key":"k"}"#), Ok(Credential::AccessKey { .. })));
        assert!(matches!(credential_from_json(r#"{"admin_email":"a","admin_password":"b"}"#), Ok(Credential::Password { .. })));
        assert!(credential_from_json(r#"{"access_id":"p-1","access_key":"k","admin_email":"a","admin_password":"b"}"#).is_err());
        assert!(credential_from_json(r#"{"access_id":"p-1"}"#).is_err());
        assert!(credential_from_json("not json").is_err());
    }

    #[test]
    fn a_refusal_never_echoes_the_page_answer() {
        let canary = "NOT-A-REAL-canary";
        let err = credential_from_json(&format!("{{\"admin_email\":\"{canary}\"}}")).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(!err.contains(canary));
        let err = credential_from_json(canary).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(!err.contains(canary));
    }
}
