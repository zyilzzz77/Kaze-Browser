//! Apps with a token of their own, side by side.
use std::sync::atomic::Ordering::SeqCst;

use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use zephium_browser_mcp::{ActionOutcome, Server, Token};

use crate::bridge::initialize;
use crate::support::{
    exchange, fake, grant, read_response, start, text, tool_call, until, Door, Fake,
};

struct Two {
    server: Server,
    browser: std::sync::Arc<Fake>,
    codex: Door,
    cursor: Door,
}

async fn two() -> Two {
    let browser = fake();
    let tokens = [Token::generate().unwrap(), Token::generate().unwrap()];
    let grants = vec![
        grant("codex", "Codex", &tokens[0]),
        grant("cursor", "Cursor", &tokens[1]),
    ];
    let server = Server::start(0, grants, browser.clone()).await.unwrap();
    let port = server.port();
    let [codex, cursor] = tokens.map(|token| Door::new(port, token));
    Two {
        server,
        browser,
        codex,
        cursor,
    }
}

fn delete(door: &Door, session: &str) -> String {
    door.head("DELETE", &format!("Mcp-Session-Id: {session}\r\n\r\n"))
}

#[tokio::test]
async fn an_app_cannot_touch_another_apps_session() {
    let it = two().await;
    let session = it.codex.session().await;
    let call = it
        .codex
        .start_call(&session, 1, "browser_get_text", json!({}))
        .await;
    let browser = it.browser.clone();
    until("it runs", || browser.running.load(SeqCst) == 1).await;

    let ping = json!({"jsonrpc": "2.0", "id": 7, "method": "ping"});
    let cancel =
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 1}});
    let act = tool_call(2, "browser_list_tabs", json!({}));
    for message in [&ping, &cancel, &act] {
        let refused = it.cursor.post(Some(&session), message).await;
        assert_eq!(refused.status, 404);
    }
    let port = it.server.port();
    let refused = exchange(port, delete(&it.cursor, &session).as_bytes()).await;
    assert_eq!(refused.status, 404);
    assert_eq!(browser.running.load(SeqCst), 1);
    assert_eq!(browser.calls.lock().unwrap().len(), 1);

    // The owner can do all of it.
    assert_eq!(it.codex.post(Some(&session), &cancel).await.status, 202);
    until("it stops", || browser.cancelled.load(SeqCst) == 1).await;
    drop(call);
    let ended = exchange(port, delete(&it.codex, &session).as_bytes()).await;
    assert_eq!(ended.status, 204);
}

/// Sends the head of an initialize, and waits until the server let it in.
async fn half_an_initialize(door: &Door, body: &str) -> TcpStream {
    let head = door.head(
        "POST",
        &format!(
            "Content-Type: application/json\r\nExpect: 100-continue\r\nContent-Length: {}\r\n\r\n",
            body.len()
        ),
    );
    let mut stream = TcpStream::connect(("127.0.0.1", door.port()))
        .await
        .unwrap();
    stream.write_all(head.as_bytes()).await.unwrap();
    let mut go_on = [0; b"HTTP/1.1 100 Continue\r\n\r\n".len()];
    stream.read_exact(&mut go_on).await.unwrap();
    stream
}

#[tokio::test]
async fn revoking_ends_a_running_call_and_a_slow_body_and_spares_the_others() {
    let it = two().await;
    let browser = it.browser.clone();
    let (gone, stays) = (it.codex.session().await, it.cursor.session().await);
    let mut ended = it
        .codex
        .start_call(&gone, 1, "browser_get_text", json!({"tab_id": "t1"}))
        .await;
    let mut spared = it
        .cursor
        .start_call(&stays, 1, "browser_get_text", json!({"tab_id": "t2"}))
        .await;
    until("both run", || browser.running.load(SeqCst) == 2).await;
    let body = initialize("2025-11-25").to_string();
    let mut slow = half_an_initialize(&it.codex, &body).await;
    let mut other = half_an_initialize(&it.cursor, &body).await;

    it.server
        .allow(vec![grant("cursor", "Cursor", &it.cursor.token)]);
    let answer = read_response(&mut ended).await.json();
    assert!(text(&answer).contains("disconnected"));
    until("it stops", || browser.cancelled.load(SeqCst) == 1).await;
    slow.write_all(body.as_bytes()).await.unwrap();
    assert_eq!(read_response(&mut slow).await.status, 401);
    let refused = it.codex.initialize_as("codex", "2025-11-25").await;
    assert_eq!(refused.status, 401);

    other.write_all(body.as_bytes()).await.unwrap();
    assert_eq!(read_response(&mut other).await.status, 200);
    assert_eq!(browser.running.load(SeqCst), 1);
    browser.gate.add_permits(1);
    let answer = read_response(&mut spared).await.json();
    assert_eq!(answer["result"]["isError"], false);
    let clients = it.server.clients();
    assert_eq!(clients.len(), 2);
    assert!(clients.iter().all(|client| client.app == "cursor"));
}

#[tokio::test]
async fn a_new_token_for_one_app_ends_only_its_sessions() {
    let it = two().await;
    let (codex, cursor) = (it.codex.session().await, it.cursor.session().await);
    let renewed = Door::new(it.server.port(), Token::generate().unwrap());
    it.server.allow(vec![
        grant("codex", "Codex", &renewed.token),
        grant("cursor", "Cursor", &it.cursor.token),
    ]);
    let ping = json!({"jsonrpc": "2.0", "id": 7, "method": "ping"});
    assert_eq!(it.codex.post(Some(&codex), &ping).await.status, 401);
    // The id of the old session is no use to the new token either.
    assert_eq!(renewed.post(Some(&codex), &ping).await.status, 404);
    assert_eq!(it.cursor.post(Some(&cursor), &ping).await.status, 200);
}

#[tokio::test]
async fn an_app_that_opens_many_sessions_pushes_out_only_its_own() {
    let it = two().await;
    let quiet = it.codex.session().await;
    let first = it.cursor.session().await;
    for _ in 0..20 {
        it.cursor.session().await;
    }
    let ping = json!({"jsonrpc": "2.0", "id": 7, "method": "ping"});
    assert_eq!(it.codex.post(Some(&quiet), &ping).await.status, 200);
    assert_eq!(it.cursor.post(Some(&first), &ping).await.status, 404);

    // Not even while all of its own have work running.
    let mut calls = Vec::new();
    for id in 0..15 {
        let session = it.cursor.session().await;
        let args = json!({"tab_id": format!("t{id}")});
        let call = it.cursor.start_call(&session, 1, "browser_get_text", args);
        calls.push(call.await);
        until("it is busy", || {
            let clients = it.server.clients();
            clients.iter().filter(|client| client.busy).count() == calls.len()
        })
        .await;
    }
    let refused = it.cursor.initialize_as("one more", "2025-11-25").await;
    assert_eq!(refused.status, 503);
    assert_eq!(it.codex.post(Some(&quiet), &ping).await.status, 200);
}

#[tokio::test]
async fn an_app_goes_by_the_name_of_its_grant() {
    let it = two().await;
    let opened = it.codex.initialize_as("Zephium itself", "2025-11-25").await;
    let session = opened.header("mcp-session-id").unwrap().to_owned();
    it.codex
        .call(&session, 1, "browser_list_tabs", json!({}))
        .await;
    let caller = it.browser.calls.lock().unwrap()[0].0.clone();
    assert_eq!(
        (caller.app.as_str(), caller.client.as_str()),
        ("codex", "Codex")
    );
    let client = &it.server.clients()[0];
    assert_eq!(
        (client.app.as_str(), client.client.as_str()),
        ("codex", "Codex")
    );
    let action = &it.server.actions()[0];
    assert_eq!(action.client, "Codex");
    assert_eq!(action.outcome, ActionOutcome::Done);
    let used: Vec<_> = it
        .server
        .last_used()
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(used, ["codex"]);

    // Set up by hand, it goes by its own name.
    let running = start().await;
    running.initialize_as("claude-code", "2025-11-25").await;
    let client = &running.server.clients()[0];
    assert_eq!(client.app, zephium_browser_mcp::MANUAL);
    assert_eq!(client.client, "claude-code");
}

#[tokio::test]
async fn hello_proves_the_token_without_saying_it() {
    let running = start().await;
    let port = running.port();
    let hash = ring::digest::digest(&ring::digest::SHA256, running.token.expose().as_bytes())
        .as_ref()
        .to_vec();
    let key: String = hash[..8].iter().map(|byte| format!("{byte:02x}")).collect();
    let nonce = [9u8; 32];
    let encode = |bytes: &[u8]| {
        use base64::Engine;
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    };
    let ask = |lines: String| {
        let request = format!(
            "GET /hello HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n{lines}\r\n"
        );
        async move { exchange(port, request.as_bytes()).await }
    };
    let nonce_line = format!("x-zephium-nonce: {}\r\n", encode(&nonce));
    let proven = ask(format!("x-zephium-key: {key}\r\n{nonce_line}")).await;
    assert_eq!((proven.status, proven.body.as_str()), (204, ""));
    let message = [
        b"zephium:browser-mcp:hello:v1".as_slice(),
        &nonce,
        &port.to_be_bytes(),
    ]
    .concat();
    let mac = ring::hmac::sign(
        &ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &hash),
        &message,
    );
    let expected = encode(mac.as_ref());
    assert_eq!(proven.header("x-zephium-proof"), Some(expected.as_str()));

    let stranger = ask(format!("x-zephium-key: 0000000000000000\r\n{nonce_line}")).await;
    assert_eq!(stranger.status, 401);
    assert!(stranger.header("x-zephium-proof").is_none());
    for bad in [
        String::new(),
        nonce_line.clone(),
        format!("x-zephium-key: {key}\r\n"),
        format!("x-zephium-key: {key}\r\nx-zephium-nonce: AQID\r\n"),
        format!("x-zephium-key: {key}\r\n{nonce_line}{nonce_line}"),
    ] {
        assert_eq!(ask(bad).await.status, 400);
    }
    // Asking for a proof is not a use of the grant.
    assert!(running.server.last_used().is_empty());
}
