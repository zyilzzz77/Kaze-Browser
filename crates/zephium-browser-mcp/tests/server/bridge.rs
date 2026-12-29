//! The stdio bridge over pipes, in front of a real server.
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{
    AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf,
};
use tokio::task::JoinHandle;
use zephium_browser_mcp::bridge::{run, Connection, Problem, Source};
use zephium_browser_mcp::Token;

use crate::support::{manual, start, start_on, text, tool_call, until, Running};

pub struct Fixed {
    pub answer: Mutex<Result<Connection, Problem>>,
    pub asked: AtomicUsize,
}

impl Fixed {
    pub fn to(running: &Running) -> Self {
        Self {
            answer: Mutex::new(Ok(connection(running))),
            asked: AtomicUsize::new(0),
        }
    }
}

impl Source for Fixed {
    fn connection(&self) -> Result<Connection, Problem> {
        self.asked.fetch_add(1, SeqCst);
        self.answer.lock().unwrap().clone()
    }
}

pub fn connection(running: &Running) -> Connection {
    Connection {
        url: format!("http://127.0.0.1:{}/mcp", running.port()),
        token: running.token.clone(),
    }
}

pub struct Agent {
    pub input: WriteHalf<DuplexStream>,
    output: Lines<BufReader<ReadHalf<DuplexStream>>>,
    pub bridge: JoinHandle<std::io::Result<()>>,
}

impl Agent {
    pub fn new(source: Arc<dyn Source>) -> Self {
        let (agent, ours) = tokio::io::duplex(64 * 1024);
        let (stdin, stdout) = tokio::io::split(ours);
        let bridge = tokio::spawn(run(source, stdin, stdout));
        let (output, input) = tokio::io::split(agent);
        Self {
            input,
            output: BufReader::new(output).lines(),
            bridge,
        }
    }

    pub async fn send(&mut self, message: &Value) {
        self.write(&format!("{message}\n")).await;
    }

    async fn write(&mut self, text: &str) {
        self.input.write_all(text.as_bytes()).await.unwrap();
    }

    /// The next line, which must be a JSON-RPC message.
    pub async fn next(&mut self) -> Value {
        self.next_within(Duration::from_secs(20)).await
    }

    pub async fn next_within(&mut self, limit: Duration) -> Value {
        let line = tokio::time::timeout(limit, self.output.next_line())
            .await
            .expect("an answer")
            .unwrap()
            .expect("the bridge still runs");
        let message: Value = serde_json::from_str(&line).unwrap();
        assert!(message.is_array() || message["jsonrpc"] == "2.0", "{line}");
        message
    }

    pub async fn ask(&mut self, message: &Value) -> Value {
        self.send(message).await;
        self.next().await
    }

    pub async fn initialize(&mut self) -> Value {
        let answer = self.ask(&initialize("2025-11-25")).await;
        self.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await;
        answer
    }
}

pub fn initialize(version: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": "start", "method": "initialize", "params": {
        "protocolVersion": version, "capabilities": {}, "clientInfo": {"name": "piped"},
    }})
}

pub fn list_tabs(id: u64) -> Value {
    tool_call(id, "browser_list_tabs", json!({}))
}

#[tokio::test]
async fn it_passes_messages_on_and_ends_the_session() {
    let running = start().await;
    let mut agent = Agent::new(Arc::new(Fixed::to(&running)));
    let opened = agent.initialize().await;
    assert_eq!(opened["id"], "start");
    assert_eq!(opened["result"]["protocolVersion"], "2025-11-25");
    // A blank line is nothing, and the notification got no answer.
    agent.write("\r\n").await;
    assert_eq!(agent.ask(&list_tabs(1)).await["id"], 1);
    assert_eq!(running.server.clients()[0].client, "piped");

    agent.write("{broken\n").await;
    let broken = agent.next().await;
    assert_eq!(broken["error"]["code"], -32700);
    assert_eq!(broken["id"], Value::Null);
    let odd = agent
        .ask(&json!({"jsonrpc": "2.0", "id": 2, "method": "logging/setLevel"}))
        .await;
    assert_eq!(odd["error"]["code"], -32601);

    agent.input.shutdown().await.unwrap();
    agent.bridge.await.unwrap().unwrap();
    assert!(running.server.clients().is_empty());
    assert!(agent.output.next_line().await.unwrap().is_none());
}

#[tokio::test]
async fn calls_run_side_by_side_and_can_be_cancelled() {
    let running = start().await;
    let browser = running.browser.clone();
    let mut agent = Agent::new(Arc::new(Fixed::to(&running)));
    agent.initialize().await;
    agent
        .send(&tool_call(1, "browser_get_text", json!({})))
        .await;
    until("it runs", || browser.running.load(SeqCst) == 1).await;
    assert_eq!(agent.ask(&list_tabs(2)).await["id"], 2);
    let same = agent.ask(&list_tabs(1)).await;
    assert_eq!(same["error"]["code"], -32000);

    agent
        .send(&json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 1}}))
        .await;
    until("it stops", || browser.cancelled.load(SeqCst) == 1).await;
    // The next line answers the next call: the cancelled one gets none.
    assert_eq!(agent.ask(&list_tabs(3)).await["id"], 3);
}

#[tokio::test]
async fn too_many_calls_are_refused_and_notes_still_pass() {
    let running = start().await;
    let mut agent = Agent::new(Arc::new(Fixed::to(&running)));
    agent.initialize().await;
    for id in 0..20 {
        let args = json!({"tab_id": format!("t{id}")});
        agent.send(&tool_call(id, "browser_get_text", args)).await;
    }
    let refused = agent.ask(&list_tabs(99)).await;
    assert_eq!(refused["id"], 99);
    assert_eq!(refused["error"]["code"], -32000);
    let browser = running.browser.clone();
    until("calls run", || browser.running.load(SeqCst) == 8).await;
    agent
        .send(&json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 0}}))
        .await;
    browser.gate.add_permits(20);
    let mut ids = Vec::new();
    for _ in 1..20 {
        ids.push(agent.next().await["id"].as_u64().unwrap());
    }
    ids.sort_unstable();
    assert_eq!(ids, (1..20).collect::<Vec<_>>());
}

#[tokio::test]
async fn closing_the_input_stops_what_runs() {
    let running = start().await;
    let browser = running.browser.clone();
    let mut agent = Agent::new(Arc::new(Fixed::to(&running)));
    agent.initialize().await;
    agent
        .send(&tool_call(1, "browser_get_text", json!({})))
        .await;
    until("it runs", || browser.running.load(SeqCst) == 1).await;
    agent.input.shutdown().await.unwrap();
    agent.bridge.await.unwrap().unwrap();
    until("it stops", || browser.cancelled.load(SeqCst) == 1).await;
    assert!(running.server.clients().is_empty());
}

#[tokio::test]
async fn losing_the_output_ends_the_bridge() {
    let running = start().await;
    let (_agent_in, stdin) = tokio::io::duplex(1024);
    let (stdout, agent_out) = tokio::io::duplex(1024);
    let source = Arc::new(Fixed::to(&running));
    let bridge = tokio::spawn(run(source, stdin, stdout));
    let mut agent_in = _agent_in;
    drop(agent_out);
    agent_in
        .write_all(format!("{}\n", initialize("2025-11-25")).as_bytes())
        .await
        .unwrap();
    let ended = tokio::time::timeout(Duration::from_secs(10), bridge).await;
    assert!(ended.unwrap().unwrap().is_ok());
    assert!(running.server.clients().is_empty());
}

#[tokio::test]
async fn it_finds_zephium_again_after_a_restart() {
    let running = start().await;
    let source = Arc::new(Fixed::to(&running));
    let mut agent = Agent::new(source.clone());
    agent.initialize().await;
    agent.ask(&list_tabs(1)).await;
    assert_eq!(source.asked.load(SeqCst), 1);

    // The same server lost the session: one is opened for all who need it.
    running.server.disconnect();
    for id in 2..6 {
        agent.send(&list_tabs(id)).await;
    }
    for _ in 2..6 {
        assert_eq!(agent.next().await["result"]["isError"], false);
    }
    assert_eq!(running.server.clients().len(), 1);
    assert_eq!(running.server.clients()[0].client, "piped");
    assert_eq!(source.asked.load(SeqCst), 1);

    // A new token, read again after the first refusal.
    let token = Token::generate().unwrap();
    running.server.allow(manual(&token));
    *source.answer.lock().unwrap() = Ok(Connection {
        token,
        ..connection(&running)
    });
    assert_eq!(agent.ask(&list_tabs(6)).await["result"]["isError"], false);
    assert_eq!(source.asked.load(SeqCst), 2);

    // Gone, and then back with another port and token.
    let port = running.port();
    running.server.stop().await;
    *source.answer.lock().unwrap() = Err(Problem::NotRunning);
    let gone = agent.ask(&list_tabs(7)).await;
    assert_eq!(gone["id"], 7);
    assert!(gone["error"]["message"]
        .as_str()
        .unwrap()
        .contains("start Zephium"));
    let back = start().await;
    assert_ne!(back.port(), 0);
    *source.answer.lock().unwrap() = Ok(connection(&back));
    let answer = agent.ask(&list_tabs(8)).await;
    assert_eq!(text(&answer), r#"{"tabs":[{"id":"t1"}]}"#);
    drop(start_on(port).await);
}

#[tokio::test]
async fn problems_are_answers_and_never_reveal_the_token() {
    let running = start().await;
    let source = Arc::new(Fixed::to(&running));
    let wrong = Token::generate().unwrap();
    for (answer, says) in [
        (Err(Problem::Disabled), "turn it on"),
        (Err(Problem::NotRunning), "start Zephium"),
        (Err(Problem::Unreadable), "setup command"),
        (
            Ok(Connection {
                token: wrong.clone(),
                ..connection(&running)
            }),
            "disconnected in Zephium",
        ),
        (
            Ok(Connection {
                url: "http://example.com/mcp".into(),
                token: wrong.clone(),
            }),
            "setup command",
        ),
    ] {
        *source.answer.lock().unwrap() = answer;
        let mut agent = Agent::new(source.clone());
        let refused = agent.ask(&initialize("2025-11-25")).await;
        assert_eq!(refused["id"], "start");
        let message = refused["error"]["message"].as_str().unwrap();
        assert!(message.contains("Settings > Connections"), "{message}");
        assert!(message.contains(says), "{message}");
        assert!(!message.contains(wrong.expose()));
        // A notification fails in silence.
        agent
            .send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await;
        *source.answer.lock().unwrap() = Ok(connection(&running));
        let opened = agent.ask(&initialize("2025-11-25")).await;
        assert!(opened["result"].is_object());
    }
}

#[tokio::test]
async fn a_batch_passes_as_one_line() {
    let running = start().await;
    let source = Arc::new(Fixed::to(&running));
    let mut agent = Agent::new(source.clone());
    agent.ask(&initialize("2025-03-26")).await;
    let batch = json!([list_tabs(1), {"jsonrpc": "2.0", "method": "notifications/initialized"}, list_tabs(2)]);
    assert_eq!(agent.ask(&batch).await.as_array().unwrap().len(), 2);
    running.server.stop().await;
    *source.answer.lock().unwrap() = Err(Problem::Disabled);
    let refused = agent.ask(&batch).await;
    let ids: Vec<_> = refused
        .as_array()
        .unwrap()
        .iter()
        .map(|a| &a["id"])
        .collect();
    assert_eq!(ids, [1, 2]);
}
