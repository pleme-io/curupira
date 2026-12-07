//! Fetch reads in a real browser: a same-origin GET with the page's session,
//! judged found / empty / absent / blind. A failed fetch must never read as empty.

use curupira_e2e::{Route, eval_json, with_fixture_routes};
use curupira_sites::emit::emit_fetch_call;
use curupira_sites::profile::{FetchPath, JsonPointer};

fn routes() -> Vec<Route> {
    let json = |path, body: &str| Route { path, status: 200, content_type: "application/json", body: body.to_string() };
    vec![
        json("/api/rules", r#"{"status":"success","data":{"groups":[{"name":"a"},{"name":"b"}],"a/b":{"~":7}}}"#),
        json("/api/none", r#"{"data":{"groups":[]}}"#),
        json("/api/echo", r#"{"ok":true}"#),
        Route { path: "/api/denied", status: 401, content_type: "application/json", body: r#"{"message":"Unauthorized"}"#.into() },
        Route { path: "/api/html", status: 200, content_type: "text/html", body: "<html>sign in</html>".into() },
    ]
}

async fn read(page: &chromiumoxide::Page, path: &str, ptr: &str, limit: usize, params: serde_json::Value) -> serde_json::Value {
    let js = emit_fetch_call(
        &FetchPath::parse(path).unwrap(),
        &JsonPointer::parse(ptr).unwrap(),
        limit,
        params.as_object().unwrap(),
    )
    .unwrap();
    eval_json(page, &js).await
}

#[tokio::test]
async fn a_fetch_read_says_which_of_found_empty_absent_and_blind_happened() {
    with_fixture_routes("<!doctype html><body>app</body>", routes(), |page| async move {
        let found = read(&page, "/api/rules", "/data/groups", 20_000, serde_json::json!({})).await;
        assert_eq!(found["status"], "found", "{found}");
        assert_eq!(found["http"], 200);
        assert_eq!(found["value"].as_array().map(Vec::len), Some(2), "{found}");

        let escaped = read(&page, "/api/rules", "/data/a~1b/~0", 20_000, serde_json::json!({})).await;
        assert_eq!(escaped["value"], 7, "{escaped}");

        let empty = read(&page, "/api/none", "/data/groups", 20_000, serde_json::json!({})).await;
        assert_eq!(empty["status"], "empty", "{empty}");

        let absent = read(&page, "/api/rules", "/data/nope", 20_000, serde_json::json!({})).await;
        assert_eq!(absent["status"], "absent", "{absent}");

        let denied = read(&page, "/api/denied", "", 20_000, serde_json::json!({})).await;
        assert_eq!(denied["status"], "blind", "a 401 is blind, never empty: {denied}");
        assert_eq!(denied["http"], 401);

        let html = read(&page, "/api/html", "", 20_000, serde_json::json!({})).await;
        assert_eq!(html["status"], "blind", "{html}");
        assert!(html["error"].as_str().unwrap_or_default().starts_with("not json"), "{html}");

        let missing = read(&page, "/api/{x}", "", 20_000, serde_json::json!({})).await;
        assert_eq!(missing["status"], "blind", "{missing}");

        let param = read(&page, "/api/{x}", "/ok", 20_000, serde_json::json!({"x": "echo"})).await;
        assert_eq!(param["value"], true, "{param}");

        let cut = read(&page, "/api/rules", "/data/groups", 15, serde_json::json!({})).await;
        assert_eq!(cut["truncated"], true, "{cut}");
        assert_eq!(cut["totalItems"], 2);
        assert_eq!(cut["returnedItems"], 1);
    })
    .await;
}
