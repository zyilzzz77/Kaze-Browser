//! Running tools: results, order, limits, cancelling, and what is recorded.
use std::sync::atomic::Ordering::SeqCst;

use serde_json::json;
use zephium_browser_mcp::{ActionOutcome, ToolCall};

use crate::support::{read_response, start, text, tool_call, until};

#[tokio::test]
async fn results_reach_the_agent_in_their_form() {
    let running = start().await;
    let session = running.session().await;
    let tabs = running
        .call(&session, 1, "browser_list_tabs", json!({}))
        .await;
    assert_eq!(text(&tabs), r#"{"tabs":[{"id":"t1"}]}"#);
    let picture = running
        .call(&session, 2, "browser_screenshot", json!({}))
        .await;
    let content = &picture["result"]["content"];
    assert_eq!(content[0]["mimeType"], "image/png");
    assert_eq!(content[0]["data"], "AQID");
    assert_eq!(content.as_array().unwrap().len(), 2);
    assert!(picture["result"].get("structuredContent").is_none());
    let failed = running
        .call(&session, 3, "browser_press_key", json!({"key": "Enter"}))
        .await;
    assert_eq!(failed["result"]["isError"], true);
    assert_eq!(text(&failed), "The page is not on screen.");
    let wrong = running.call(&session, 4, "browser_click", json!({})).await;
    assert_eq!(wrong["result"]["isError"], true);
    assert!(text(&wrong).contains("ref or selector"));
}

#[tokio::test]
async fn the_browser_learns_who_calls_and_the_list_who_did() {
    let running = start().await;
    let opened = running
        .initialize_as(
            "Claude\u{202e} Code\nand a very long tail that goes on",
            "2025-11-25",
        )
        .await;
    let session = opened.header("mcp-session-id").unwrap();
    running
        .call(
            session,
            1,
            "browser_click",
            json!({"ref": "e1", "tab_id": "t1"}),
        )
        .await;
    running
        .call(session, 2, "browser_press_key", json!({"key": "Enter"}))
        .await;
    let (caller, call) = running.browser.calls.lock().unwrap()[0].clone();
    assert_eq!(caller.session, session);
    assert!(caller.client.starts_with("Claude Code and a"));
    assert!(caller.client.chars().count() <= 40);
    assert_eq!(caller.version.as_deref(), Some("1.2"));
    assert!(matches!(call, ToolCall::Click { .. }));

    let actions = running.server.actions();
    assert_eq!(actions.len(), 2);
    assert_eq!(actions[0].tool, "browser_press_key");
    assert_eq!(actions[0].outcome, ActionOutcome::Refused);
    assert_eq!(actions[1].tool, "browser_click");
    assert_eq!(actions[1].outcome, ActionOutcome::Done);
    assert_eq!(actions[1].site.as_deref(), Some("example.com"));
    assert_eq!(actions[1].client, caller.client);
    let clients = running.server.clients();
    assert_eq!(clients.len(), 1);
    assert!(!clients[0].busy && clients[0].last_seen_ms > 0);
    assert!(running.browser.activity.load(SeqCst) >= 5);

    let nameless = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25"}});
    running.post(None, &nameless).await;
    assert_eq!(running.server.clients()[0].client, "unknown");
}

#[tokio::test]
async fn calls_on_one_tab_take_turns_and_others_do_not_wait() {
    let running = start().await;
    let session = running.session().await;
    let args = json!({"tab_id": "t1"});
    let mut first = running
        .start_call(&session, 1, "browser_get_text", args.clone())
        .await;
    let browser = running.browser.clone();
    until("the first runs", || browser.running.load(SeqCst) == 1).await;
    let mut second = running
        .start_call(&session, 2, "browser_get_text", args)
        .await;
    until("both are known", || running.server.actions().len() == 2).await;
    // Another tab, and a call without a tab, go straight through.
    running
        .call(&session, 3, "browser_snapshot", json!({"tab_id": "t2"}))
        .await;
    running
        .call(&session, 4, "browser_list_tabs", json!({}))
        .await;
    // Nor does a search, which has a tab to itself.
    running
        .call(&session, 5, "browser_search", json!({"query": "rust"}))
        .await;
    assert_eq!(browser.calls.lock().unwrap().len(), 4);
    assert_eq!(browser.running.load(SeqCst), 1);
    browser.gate.add_permits(2);
    assert_eq!(read_response(&mut first).await.json()["id"], 1);
    assert_eq!(read_response(&mut second).await.json()["id"], 2);
}

#[tokio::test]
async fn at_most_eight_calls_run_and_hand_offs_leave_room() {
    let running = start().await;
    let session = running.session().await;
    let browser = running.browser.clone();
    let mut open = Vec::new();
    for n in 0..12 {
        let args = json!({"tab_id": format!("t{n}")});
        open.push(
            running
                .start_call(&session, n, "browser_get_text", args)
                .await,
        );
    }
    until("all are known", || running.server.actions().len() == 12).await;
    until("eight run", || browser.running.load(SeqCst) == 8).await;
    browser.gate.add_permits(12);
    for stream in &mut open {
        assert_eq!(read_response(stream).await.status, 200);
    }
    assert_eq!(browser.most.load(SeqCst), 8);

    let ask = |tab: &str| json!({"tab_id": tab, "message": "Sign in"});
    let tool = "browser_request_user_action";
    let _one = running.start_call(&session, 20, tool, ask("a")).await;
    let _two = running.start_call(&session, 21, tool, ask("b")).await;
    until("both wait for the user", || {
        browser.running.load(SeqCst) == 2
    })
    .await;
    let third = running.call(&session, 22, tool, ask("c")).await;
    assert_eq!(third["result"]["isError"], true);
    let tabs = running
        .call(&session, 23, "browser_list_tabs", json!({}))
        .await;
    assert_eq!(tabs["result"]["isError"], false);
}

#[tokio::test]
async fn a_cancelled_call_stops_and_gets_no_answer() {
    let running = start().await;
    let session = running.session().await;
    let browser = running.browser.clone();
    let mut call = running
        .start_call(&session, 9, "browser_get_text", json!({}))
        .await;
    until("it runs", || browser.running.load(SeqCst) == 1).await;
    assert!(running.server.clients()[0].busy);
    let same = running
        .call(&session, 9, "browser_list_tabs", json!({}))
        .await;
    assert_eq!(same["error"]["code"], -32600);

    let cancel = |id: serde_json::Value| json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": id}});
    // Another session, and another type of id, must not stop it.
    let other = running.session().await;
    running.post(Some(&other), &cancel(json!(9))).await;
    running.post(Some(&session), &cancel(json!("9"))).await;
    assert_eq!(browser.cancelled.load(SeqCst), 0);

    let accepted = running.post(Some(&session), &cancel(json!(9))).await;
    assert_eq!(accepted.status, 202);
    let answer = read_response(&mut call).await;
    assert_eq!((answer.status, answer.body.as_str()), (202, ""));
    assert_eq!(browser.cancelled.load(SeqCst), 1);
    assert_eq!(
        running.server.actions()[0].outcome,
        ActionOutcome::Cancelled
    );
}

#[tokio::test]
async fn hanging_up_cancels_the_call() {
    let running = start().await;
    let session = running.session().await;
    let browser = running.browser.clone();
    let call = running
        .start_call(&session, 1, "browser_get_text", json!({}))
        .await;
    until("it runs", || browser.running.load(SeqCst) == 1).await;
    drop(call);
    until("it stops", || browser.cancelled.load(SeqCst) == 1).await;
    until("it is recorded", || {
        running.server.actions()[0].outcome == ActionOutcome::Cancelled
    })
    .await;
    // The tab and the slot are free again.
    browser.gate.add_permits(1);
    let next = running
        .call(&session, 1, "browser_get_text", json!({}))
        .await;
    assert_eq!(text(&next), "done");
}

#[tokio::test]
async fn disconnecting_ends_running_calls_with_a_word() {
    let running = start().await;
    let session = running.session().await;
    let browser = running.browser.clone();
    let mut call = running
        .start_call(&session, 1, "browser_get_text", json!({}))
        .await;
    until("it runs", || browser.running.load(SeqCst) == 1).await;
    running.server.disconnect();
    let answer = read_response(&mut call).await.json();
    assert_eq!(answer["result"]["isError"], true);
    assert!(text(&answer).contains("disconnected"));
    assert_eq!(browser.cancelled.load(SeqCst), 1);
}

#[tokio::test]
async fn a_batch_runs_in_order_and_its_parts_can_be_cancelled() {
    let running = start().await;
    let old = running.initialize_as("old", "2025-03-26").await;
    let old = old.header("mcp-session-id").unwrap().to_owned();
    let browser = running.browser.clone();
    let batch = json!([
        tool_call(1, "browser_get_text", json!({})),
        tool_call(2, "browser_snapshot", json!({})),
        tool_call(3, "browser_list_tabs", json!({})),
    ]);
    let waiting = {
        let request = running.post_bytes(Some(&old), &batch.to_string());
        let port = running.port();
        tokio::spawn(async move { crate::support::exchange(port, request.as_bytes()).await })
    };
    until("the first runs", || browser.running.load(SeqCst) == 1).await;
    let cancel =
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 2}});
    running.post(Some(&old), &cancel).await;
    browser.gate.add_permits(1);
    let answers = waiting.await.unwrap().json();
    let ids: Vec<_> = answers
        .as_array()
        .unwrap()
        .iter()
        .map(|answer| answer["id"].as_u64())
        .collect();
    assert_eq!(ids, [Some(1), Some(3)]);
    let ran: Vec<_> = browser
        .calls
        .lock()
        .unwrap()
        .iter()
        .map(|(_, call)| call.name())
        .collect();
    assert_eq!(ran, ["browser_get_text", "browser_list_tabs"]);
}

#[tokio::test]
async fn the_seventeenth_agent_replaces_the_quietest() {
    let running = start().await;
    let first = running.session().await;
    let second = running.session().await;
    for _ in 2..16 {
        running.session().await;
    }
    let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
    assert_eq!(running.post(Some(&first), &ping).await.status, 200);
    running.session().await;
    assert_eq!(running.server.clients().len(), 16);
    assert_eq!(running.post(Some(&first), &ping).await.status, 200);
    assert_eq!(running.post(Some(&second), &ping).await.status, 404);
}
