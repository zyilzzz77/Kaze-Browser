//! Things that went wrong once.
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use zephium_browser_mcp::bridge::{Connection, Problem};
use zephium_browser_mcp::{
    Answer, BrowserTools, Caller, Server, Token, ToolCall, ToolFuture, ToolOutput,
};

use crate::bridge::{connection, initialize, list_tabs, Agent, Fixed};
use crate::support::{manual, read_response, start, text, tool_call, until, Running};

/// A browser that looks at the list of agents whenever it is told to, as the
/// toolbar does.
#[derive(Default)]
struct Toolbar {
    server: OnceLock<Arc<Server>>,
    /// How many agents were busy the last time it looked.
    busy: AtomicUsize,
}

impl BrowserTools for Toolbar {
    fn js_allowed(&self) -> bool {
        false
    }

    fn call(&self, _: Caller, call: ToolCall) -> ToolFuture {
        Box::pin(async move {
            if matches!(call, ToolCall::GetText { .. }) {
                std::future::pending::<()>().await;
            }
            Ok(Answer {
                output: ToolOutput::Text("done".into()),
                site: None,
            })
        })
    }

    fn activity(&self) {
        if let Some(server) = self.server.get() {
            let busy = server.clients().iter().filter(|client| client.busy).count();
            self.busy.store(busy, SeqCst);
        }
    }
}

#[tokio::test]
async fn the_toolbar_hears_when_an_agent_is_done() {
    let toolbar = Arc::new(Toolbar::default());
    let token = Token::generate().unwrap();
    let server = Server::start(0, manual(&token), toolbar.clone())
        .await
        .unwrap();
    let server = Arc::new(server);
    assert!(toolbar.server.set(server.clone()).is_ok());
    let head = |session: &str, body: &Value| {
        let body = body.to_string();
        format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nConnection: close\r\nContent-Type: application/json\r\n{session}Content-Length: {}\r\n\r\n{body}",
            server.port(),
            token.expose(),
            body.len()
        )
    };
    let port = server.port();
    let opened =
        crate::support::exchange(port, head("", &initialize("2025-03-26")).as_bytes()).await;
    let session = format!(
        "Mcp-Session-Id: {}\r\n",
        opened.header("mcp-session-id").unwrap()
    );
    crate::support::exchange(port, head(&session, &list_tabs(1)).as_bytes()).await;
    assert_eq!(toolbar.busy.load(SeqCst), 0, "after a call");

    // Hanging up on a batch also drops the calls that had not begun.
    let batch = json!([tool_call(2, "browser_get_text", json!({})), list_tabs(3)]);
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    stream
        .write_all(head(&session, &batch).as_bytes())
        .await
        .unwrap();
    until("it runs", || toolbar.busy.load(SeqCst) == 1).await;
    drop(stream);
    until("it stops", || !server.clients()[0].busy).await;
    until("the toolbar knows", || toolbar.busy.load(SeqCst) == 0).await;
}

#[tokio::test]
async fn a_refusal_arrives_although_the_body_was_not_wanted() {
    let running = start().await;
    let wrong = Token::generate().unwrap();
    let mut lost = 0;
    for _ in 0..40 {
        let body = "x".repeat(900_000);
        let request = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            running.port(), wrong.expose(), body.len()
        );
        let mut stream = TcpStream::connect(("127.0.0.1", running.port()))
            .await
            .unwrap();
        let sent = stream.write_all(request.as_bytes()).await;
        let mut bytes = Vec::new();
        let read = tokio::io::AsyncReadExt::read_to_end(&mut stream, &mut bytes).await;
        if sent.is_err() || read.is_err() || !bytes.starts_with(b"HTTP/1.1 401") {
            lost += 1;
        }
    }
    assert_eq!(lost, 0);
}

#[tokio::test]
async fn a_long_call_survives_a_new_token() {
    let running = start().await;
    let source = Arc::new(Fixed::to(&running));
    let mut agent = Agent::new(source.clone());
    agent.initialize().await;
    // JavaScript is off here, so a call that got through is refused for that.
    let script = json!({"expression": "\u{1f600}".repeat(50_000)});
    for id in 0..20 {
        let token = Token::generate().unwrap();
        running.server.allow(manual(&token));
        *source.answer.lock().unwrap() = Ok(Connection {
            token,
            ..connection(&running)
        });
        let call = tool_call(id, "browser_evaluate", script.clone());
        let answer = agent.ask(&call).await;
        assert!(answer["result"]["isError"] == true, "{answer}");
    }
}

#[tokio::test]
async fn a_new_token_shuts_out_an_agent_that_is_still_connecting() {
    let running = start().await;
    let body = initialize("2025-11-25").to_string();
    let head = running.head(
        "POST",
        &format!(
            "Content-Type: application/json\r\nExpect: 100-continue\r\nContent-Length: {}\r\n\r\n",
            body.len()
        ),
    );
    let mut late = TcpStream::connect(("127.0.0.1", running.port()))
        .await
        .unwrap();
    late.write_all(head.as_bytes()).await.unwrap();
    // The server asks for the body once the old token has let the head in.
    let mut go_on = [0; b"HTTP/1.1 100 Continue\r\n\r\n".len()];
    tokio::io::AsyncReadExt::read_exact(&mut late, &mut go_on)
        .await
        .unwrap();
    assert!(go_on.starts_with(b"HTTP/1.1 100"));
    let activity = running.browser.activity.load(SeqCst);
    running.server.allow(manual(&Token::generate().unwrap()));
    late.write_all(body.as_bytes()).await.unwrap();
    let refused = read_response(&mut late).await;
    assert_eq!(refused.status, 401);
    assert!(refused
        .header("www-authenticate")
        .unwrap()
        .starts_with("Bearer resource_metadata="));
    assert!(refused.header("mcp-session-id").is_none());
    // The refusal at the door names no id, so this one came from the inside.
    assert_eq!(refused.json()["id"], "start");
    assert!(running.server.clients().is_empty());
    assert_eq!(running.browser.activity.load(SeqCst), activity + 1);
}

#[tokio::test]
async fn a_batch_of_notes_can_cancel_a_call() {
    let running = start().await;
    let browser = running.browser.clone();
    let mut agent = Agent::new(Arc::new(Fixed::to(&running)));
    agent.ask(&initialize("2025-03-26")).await;
    agent
        .send(&tool_call(1, "browser_get_text", json!({})))
        .await;
    until("it runs", || browser.running.load(SeqCst) == 1).await;
    agent
        .send(&json!([{"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 1}}]))
        .await;
    until("it stops", || browser.cancelled.load(SeqCst) == 1).await;
    assert_eq!(agent.ask(&list_tabs(2)).await["id"], 2);
}

#[tokio::test]
async fn an_unwanted_body_holds_no_place() {
    let running = start().await;
    let mut stream = TcpStream::connect(("127.0.0.1", running.port()))
        .await
        .unwrap();
    stream
        .write_all(
            b"POST /mcp HTTP/1.1\r\nHost: evil.example\r\nContent-Length: 1000000000\r\n\r\nx",
        )
        .await
        .unwrap();
    let began = std::time::Instant::now();
    assert_eq!(read_response(&mut stream).await.status, 403);
    assert!(began.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn every_refusal_on_the_bridge_carries_the_id() {
    let running = start().await;
    let source = Arc::new(Fixed::to(&running));
    // An address without the path, as a person might type it.
    source.answer.lock().unwrap().as_mut().unwrap().url =
        format!("http://127.0.0.1:{}", running.port());
    let mut agent = Agent::new(source.clone());
    let refused = agent.ask(&initialize("2025-11-25")).await;
    assert_eq!(refused["id"], "start");
    assert!(refused["error"]["message"]
        .as_str()
        .unwrap()
        .contains("setup command"));
    // Corrected details are picked up.
    *source.answer.lock().unwrap() = Ok(connection(&running));
    assert!(agent.initialize().await["result"].is_object());
    // This session has no batches, and each request hears about it.
    let refused = agent.ask(&json!([list_tabs(1), list_tabs(2)])).await;
    let ids: Vec<_> = refused
        .as_array()
        .unwrap()
        .iter()
        .map(|a| (&a["id"], &a["error"]["code"]))
        .collect();
    assert_eq!(
        ids,
        [(&json!(1), &json!(-32600)), (&json!(2), &json!(-32600))]
    );
}

/// Fills the session table with agents that all have work running.
async fn crowd(running: &Running) -> Vec<TcpStream> {
    let mut calls = Vec::new();
    for n in 0..16 {
        let session = running.session().await;
        let args = json!({"tab_id": format!("t{n}")});
        calls.push(
            running
                .start_call(&session, n, "browser_get_text", args)
                .await,
        );
    }
    until("all are busy", || {
        running.server.clients().iter().filter(|c| c.busy).count() == 16
    })
    .await;
    calls
}

#[tokio::test]
async fn the_bridge_tries_again_after_a_full_house() {
    let running = start().await;
    let mut agent = Agent::new(Arc::new(Fixed::to(&running)));
    agent.initialize().await;
    // Two rounds, so that the note after initialize is through as well.
    agent.ask(&list_tabs(0)).await;
    until("it is known", || running.server.clients().len() == 1).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    running.server.disconnect();
    let calls = crowd(&running).await;
    let full = agent.ask(&list_tabs(1)).await;
    assert!(full["error"].is_object());
    drop(calls);
    until("they leave", || {
        running.server.clients().iter().all(|c| !c.busy)
    })
    .await;
    let answer = agent.ask(&list_tabs(2)).await;
    assert_eq!(answer["id"], 2);
    assert_eq!(text(&answer), r#"{"tabs":[{"id":"t1"}]}"#);
}

#[tokio::test]
async fn closing_the_input_ends_a_bridge_that_waits_for_a_silent_port() {
    // Another program has the port, takes connections and never answers.
    let silent = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let source = Arc::new(Fixed {
        answer: std::sync::Mutex::new(Ok::<_, Problem>(Connection {
            url: format!("http://{}/mcp", silent.local_addr().unwrap()),
            token: Token::generate().unwrap(),
        })),
        asked: AtomicUsize::new(0),
    });
    let mut agent = Agent::new(source.clone());
    agent.send(&initialize("2025-11-25")).await;
    let _held = silent.accept().await.unwrap();
    agent.input.shutdown().await.unwrap();
    let ended = tokio::time::timeout(Duration::from_secs(20), agent.bridge).await;
    assert!(ended.is_ok(), "it still waits");
}
