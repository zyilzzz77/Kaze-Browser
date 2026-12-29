//! What the messages mean.
use std::sync::atomic::Ordering::SeqCst;

use serde_json::{json, Value};
use zephium_browser_mcp::Token;

use crate::support::{exchange, manual, start, text, tool_call};

#[tokio::test]
async fn versions_are_echoed_or_answered_with_the_newest() {
    let running = start().await;
    for (asked, answered) in [
        ("2025-11-25", "2025-11-25"),
        ("2025-06-18", "2025-06-18"),
        ("2025-03-26", "2025-03-26"),
        ("2024-11-05", "2024-11-05"),
        ("2026-07-28", "2025-11-25"),
        ("nonsense", "2025-11-25"),
    ] {
        let response = running.initialize_as("tester", asked).await;
        assert_eq!(response.status, 200);
        assert!(response.header("mcp-session-id").unwrap().len() >= 43);
        let result = &response.json()["result"];
        assert_eq!(result["protocolVersion"], answered);
        assert!(result["capabilities"]["tools"].is_object());
        assert!(result["instructions"]
            .as_str()
            .unwrap()
            .contains("untrusted"));
    }
    let bare = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize"});
    let refused = running.post(None, &bare).await;
    assert_eq!(refused.json()["error"]["code"], -32602);
    assert!(refused.header("mcp-session-id").is_none());
}

#[tokio::test]
async fn everything_but_initialize_needs_a_live_session() {
    let running = start().await;
    let ping = json!({"jsonrpc": "2.0", "id": 7, "method": "ping"});
    let missing = running.post(None, &ping).await;
    assert_eq!(missing.status, 400);
    assert_eq!(missing.json()["id"], 7);
    let unknown = running.post(Some("nobody"), &ping).await;
    assert_eq!(unknown.status, 404);
    let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    assert_eq!(running.post(Some("nobody"), &note).await.status, 404);

    let session = running.session().await;
    let pong = running.post(Some(&session), &ping).await;
    assert_eq!(pong.status, 200);
    assert_eq!(
        pong.json(),
        json!({"jsonrpc": "2.0", "id": 7, "result": {}})
    );
    let noted = running.post(Some(&session), &note).await;
    assert_eq!((noted.status, noted.body.as_str()), (202, ""));

    let delete =
        |session: &str| running.head("DELETE", &format!("Mcp-Session-Id: {session}\r\n\r\n"));
    let port = running.port();
    assert_eq!(
        exchange(port, delete(&session).as_bytes()).await.status,
        204
    );
    assert_eq!(
        exchange(port, delete(&session).as_bytes()).await.status,
        404
    );
    assert_eq!(running.post(Some(&session), &ping).await.status, 404);
    let nameless = running.head("DELETE", "\r\n");
    assert_eq!(exchange(port, nameless.as_bytes()).await.status, 400);
}

#[tokio::test]
async fn protocol_headers_are_checked() {
    let running = start().await;
    let session = running.session().await;
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    let send = |headers: String| {
        let request = running.head(
            "POST",
            &format!(
                "Content-Type: application/json\r\n{headers}Content-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        );
        let port = running.port();
        async move { exchange(port, request.as_bytes()).await.status }
    };
    let id = format!("Mcp-Session-Id: {session}\r\n");
    assert_eq!(
        send(format!("{id}MCP-Protocol-Version: 2025-06-18\r\n")).await,
        200
    );
    assert_eq!(
        send(format!("{id}MCP-Protocol-Version: 1999-01-01\r\n")).await,
        400
    );
    assert_eq!(send(format!("{id}{id}")).await, 400);
}

#[tokio::test]
async fn unknown_methods_and_broken_messages_get_their_codes() {
    let running = start().await;
    let session = running.session().await;
    for (body, status, code) in [
        (
            json!({"jsonrpc": "2.0", "id": 1, "method": "logging/setLevel"}),
            200,
            -32601,
        ),
        (json!({"id": 1, "method": "ping"}), 400, -32600),
        (json!("ping"), 400, -32600),
        (
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call"}),
            200,
            -32602,
        ),
        (tool_call(1, "browser_nothing", json!({})), 200, -32602),
        (tool_call(1, "browser_click", json!([1])), 200, -32602),
        (
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {"cursor": "2"}}),
            200,
            -32602,
        ),
    ] {
        let response = running.post(Some(&session), &body).await;
        assert_eq!(response.status, status, "{body}");
        assert_eq!(response.json()["error"]["code"], code, "{body}");
    }
    // An answer to something that was never asked is taken and ignored.
    let stray = json!({"jsonrpc": "2.0", "id": 1, "result": {}});
    assert_eq!(running.post(Some(&session), &stray).await.status, 202);
}

#[tokio::test]
async fn a_client_that_probes_for_a_newer_protocol_can_fall_back() {
    let running = start().await;
    let probe = json!({"jsonrpc": "2.0", "id": 3, "method": "server/discover", "params": {}});
    let response = running.post(None, &probe).await;
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["id"], 3);
    assert_eq!(response.json()["error"]["code"], -32601);
}

#[tokio::test]
async fn prompts_and_resources_are_served_over_http() {
    let running = start().await;
    let session = running.session().await;

    let prompts = running
        .post(
            Some(&session),
            &json!({"jsonrpc": "2.0", "id": 10, "method": "prompts/list", "params": {}}),
        )
        .await;
    assert_eq!(prompts.status, 200);
    assert_eq!(
        prompts.json()["result"]["prompts"]
            .as_array()
            .unwrap()
            .len(),
        zephium_browser_mcp::PROMPT_COUNT
    );

    let prompt = running
        .post(
            Some(&session),
            &json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "prompts/get",
                "params": {"name": "fast-web-research", "arguments": {"topic": "tauri"}}
            }),
        )
        .await;
    assert_eq!(prompt.status, 200);
    assert!(prompt.json()["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap()
        .contains("web_fetch"));

    let resources = running
        .post(
            Some(&session),
            &json!({"jsonrpc": "2.0", "id": 12, "method": "resources/list", "params": {}}),
        )
        .await;
    assert_eq!(resources.status, 200);
    assert_eq!(
        resources.json()["result"]["resources"]
            .as_array()
            .unwrap()
            .len(),
        4
    );

    let guide = running
        .post(
            Some(&session),
            &json!({
                "jsonrpc": "2.0",
                "id": 13,
                "method": "resources/read",
                "params": {"uri": zephium_browser_mcp::URI_SKILLS_GUIDE}
            }),
        )
        .await;
    assert_eq!(guide.status, 200);
    assert!(guide.json()["result"]["contents"][0]["text"]
        .as_str()
        .unwrap()
        .contains("zephium-browser"));

    let missing = running
        .post(
            Some(&session),
            &json!({
                "jsonrpc": "2.0",
                "id": 14,
                "method": "resources/read",
                "params": {"uri": "zephium://does-not-exist"}
            }),
        )
        .await;
    assert_eq!(missing.status, 200);
    assert_eq!(missing.json()["error"]["code"], -32002);
}

#[tokio::test]
async fn batches_belong_to_the_old_versions_and_are_bounded() {
    let running = start().await;
    let old = running.initialize_as("old", "2025-03-26").await;
    let old = old.header("mcp-session-id").unwrap();
    let ping = |id: usize| json!({"jsonrpc": "2.0", "id": id, "method": "ping"});
    let mixed = json!([
        ping(1),
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        tool_call(2, "browser_list_tabs", json!({})),
        {"jsonrpc": "2.0", "id": 3, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}},
        5,
    ]);
    let answers = running.post(Some(old), &mixed).await.json();
    let ids: Vec<_> = answers
        .as_array()
        .unwrap()
        .iter()
        .map(|a| &a["id"])
        .collect();
    assert_eq!(ids, [&json!(1), &json!(2), &json!(3), &Value::Null]);
    assert_eq!(answers[2]["error"]["code"], -32600);
    assert_eq!(answers[3]["error"]["code"], -32600);

    let notes = json!([{"jsonrpc": "2.0", "method": "notifications/initialized"}]);
    assert_eq!(running.post(Some(old), &notes).await.status, 202);
    let many: Vec<_> = (0..17).map(ping).collect();
    for refused in [json!([]), json!(many)] {
        assert_eq!(running.post(Some(old), &refused).await.status, 400);
    }
    let session = running.session().await;
    let one = running.post(Some(&session), &json!([ping(1)])).await;
    assert_eq!(one.status, 400);
}

#[tokio::test]
async fn javascript_follows_the_setting_at_once() {
    let running = start().await;
    let session = running.session().await;
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    let run = json!({"expression": "1"});
    let count = |listed: Value| listed["result"]["tools"].as_array().unwrap().len();

    assert_eq!(count(running.post(Some(&session), &list).await.json()), 32);
    let refused = running
        .call(&session, 2, "browser_evaluate", run.clone())
        .await;
    assert_eq!(refused["result"]["isError"], true);
    assert!(text(&refused).contains("Settings > Connections"));
    assert!(running.browser.calls.lock().unwrap().is_empty());

    running.browser.js.store(true, SeqCst);
    assert_eq!(count(running.post(Some(&session), &list).await.json()), 33);
    let allowed = running.call(&session, 3, "browser_evaluate", run).await;
    assert_eq!(allowed["result"]["isError"], false);

    // Network requests are a switch of their own.
    let look = json!({"action": "start"});
    let refused = running
        .call(&session, 4, "browser_network", look.clone())
        .await;
    assert_eq!(refused["result"]["isError"], true);
    assert!(text(&refused).contains("Settings > Connections"));
    running.browser.devtools.store(true, SeqCst);
    assert_eq!(count(running.post(Some(&session), &list).await.json()), 34);
    let allowed = running.call(&session, 5, "browser_network", look).await;
    assert_eq!(allowed["result"]["isError"], false);
}

#[tokio::test]
async fn a_new_token_shuts_the_old_one_out() {
    let mut running = start().await;
    let session = running.session().await;
    let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
    running.server.disconnect();
    assert!(running.server.clients().is_empty());
    assert_eq!(running.post(Some(&session), &ping).await.status, 404);

    let session = running.session().await;
    let new = Token::generate().unwrap();
    running.server.allow(manual(&new));
    assert_eq!(running.post(Some(&session), &ping).await.status, 401);
    running.door.token = new;
    assert_eq!(running.post(Some(&session), &ping).await.status, 404);
    assert_eq!(running.initialize_as("a", "2025-11-25").await.status, 200);
}
