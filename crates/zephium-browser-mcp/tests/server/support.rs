//! A pretend browser, and a client that writes HTTP by hand so that wrong
//! requests can be sent as well.
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use zephium_browser_mcp::{
    Answer, BrowserTools, Caller, Grant, Server, Token, TokenHash, ToolCall, ToolFailure,
    ToolFuture, ToolOutput,
};

/// Reading text, hovering and hand-offs wait until the gate lets them through.
pub struct Fake {
    pub js: AtomicBool,
    pub devtools: AtomicBool,
    pub activity: AtomicUsize,
    pub calls: Mutex<Vec<(Caller, ToolCall)>>,
    pub gate: Arc<Semaphore>,
    pub running: Arc<AtomicUsize>,
    pub most: AtomicUsize,
    pub cancelled: Arc<AtomicUsize>,
}

struct Counted {
    running: Arc<AtomicUsize>,
    cancelled: Arc<AtomicUsize>,
    finished: bool,
}

impl Counted {
    fn finish(&mut self) {
        self.finished = true;
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.running.fetch_sub(1, SeqCst);
        if !self.finished {
            self.cancelled.fetch_add(1, SeqCst);
        }
    }
}

impl BrowserTools for Fake {
    fn js_allowed(&self) -> bool {
        self.js.load(SeqCst)
    }

    fn devtools_allowed(&self) -> bool {
        self.devtools.load(SeqCst)
    }

    fn call(&self, caller: Caller, call: ToolCall) -> ToolFuture {
        self.calls.lock().unwrap().push((caller, call.clone()));
        let now = self.running.fetch_add(1, SeqCst) + 1;
        self.most.fetch_max(now, SeqCst);
        let gate = self.gate.clone();
        let mut counted = Counted {
            running: self.running.clone(),
            cancelled: self.cancelled.clone(),
            finished: false,
        };
        Box::pin(async move {
            if matches!(
                call,
                ToolCall::GetText { .. }
                    | ToolCall::Hover { .. }
                    | ToolCall::RequestUserAction { .. }
            ) {
                gate.acquire().await.unwrap().forget();
            }
            counted.finish();
            let output = match call {
                ToolCall::ListTabs => ToolOutput::Json(json!({"tabs": [{"id": "t1"}]})),
                ToolCall::Screenshot { .. } => ToolOutput::Image {
                    mime: "image/png",
                    bytes: vec![1, 2, 3],
                    note: "800 x 600".into(),
                },
                ToolCall::PressKey { .. } => {
                    return Err(ToolFailure("The page is not on screen.".into()))
                }
                _ => ToolOutput::Text("done".into()),
            };
            Ok(Answer {
                output,
                site: Some("example.com".into()),
            })
        })
    }

    fn activity(&self) {
        self.activity.fetch_add(1, SeqCst);
    }
}

/// An app with its token, in front of the server.
pub struct Door {
    port: u16,
    pub token: Token,
}

pub struct Running {
    pub server: Server,
    pub browser: Arc<Fake>,
    pub door: Door,
}

impl Deref for Running {
    type Target = Door;

    fn deref(&self) -> &Door {
        &self.door
    }
}

pub fn grant(id: &str, name: &str, token: &Token) -> Grant {
    Grant {
        id: id.into(),
        name: Some(name.into()),
        hash: TokenHash::of(token),
    }
}

pub fn fake() -> Arc<Fake> {
    Arc::new(Fake {
        js: AtomicBool::new(false),
        devtools: AtomicBool::new(false),
        activity: AtomicUsize::new(0),
        calls: Mutex::default(),
        gate: Arc::new(Semaphore::new(0)),
        running: Arc::default(),
        most: AtomicUsize::new(0),
        cancelled: Arc::default(),
    })
}

/// The one grant for apps that were set up by hand.
pub fn manual(token: &Token) -> Vec<Grant> {
    vec![Grant::manual(TokenHash::of(token))]
}

pub async fn start() -> Running {
    start_on(0).await
}

pub async fn start_on(port: u16) -> Running {
    start_as(port, Token::generate().unwrap()).await
}

pub async fn start_as(port: u16, token: Token) -> Running {
    let browser = fake();
    let server = Server::start(port, manual(&token), browser.clone())
        .await
        .unwrap();
    let door = Door::new(server.port(), token);
    Running {
        server,
        browser,
        door,
    }
}

pub struct Response {
    pub status: u16,
    pub head: String,
    pub body: String,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }
}

/// Sends bytes as they are and reads until the server closes.
pub async fn exchange(port: u16, request: &[u8]) -> Response {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    stream.write_all(request).await.unwrap();
    read_response(&mut stream).await
}

pub async fn read_response(stream: &mut TcpStream) -> Response {
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(20), stream.read_to_end(&mut bytes))
        .await
        .expect("an answer")
        .unwrap();
    let text = String::from_utf8(bytes).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").expect("a full head");
    Response {
        status: head.split(' ').nth(1).unwrap().parse().unwrap(),
        head: head.to_owned(),
        body: body.to_owned(),
    }
}

impl Door {
    pub const fn new(port: u16, token: Token) -> Self {
        Self { port, token }
    }

    pub const fn port(&self) -> u16 {
        self.port
    }

    pub fn head(&self, method: &str, extra: &str) -> String {
        format!(
            "{method} /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nConnection: close\r\n{extra}",
            self.port(),
            self.token.expose()
        )
    }

    pub fn post_bytes(&self, session: Option<&str>, body: &str) -> String {
        let session = session.map_or(String::new(), |id| format!("Mcp-Session-Id: {id}\r\n"));
        let extra = format!(
            "Content-Type: application/json\r\n{session}Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        self.head("POST", &extra)
    }

    pub async fn post(&self, session: Option<&str>, body: &Value) -> Response {
        let request = self.post_bytes(session, &body.to_string());
        exchange(self.port(), request.as_bytes()).await
    }

    pub async fn initialize_as(&self, name: &str, version: &str) -> Response {
        self.post(
            None,
            &json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
                "protocolVersion": version,
                "capabilities": {},
                "clientInfo": {"name": name, "version": "1.2"},
            }}),
        )
        .await
    }

    pub async fn session(&self) -> String {
        let opened = self.initialize_as("tester", "2025-11-25").await;
        opened.header("mcp-session-id").unwrap().to_owned()
    }

    /// Calls a tool and returns the JSON-RPC answer.
    pub async fn call(&self, session: &str, id: u64, tool: &str, args: Value) -> Value {
        self.post(Some(session), &tool_call(id, tool, args))
            .await
            .json()
    }

    /// Starts a call and leaves it running on a connection of its own.
    pub async fn start_call(&self, session: &str, id: u64, tool: &str, args: Value) -> TcpStream {
        let request = self.post_bytes(Some(session), &tool_call(id, tool, args).to_string());
        let mut stream = TcpStream::connect(("127.0.0.1", self.port()))
            .await
            .unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        stream
    }
}

pub fn tool_call(id: u64, tool: &str, args: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": tool, "arguments": args}})
}

pub fn text(answer: &Value) -> &str {
    answer["result"]["content"][0]["text"].as_str().unwrap()
}

/// Waits for something that happens on another task.
pub async fn until(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..1_000 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never happened: {what}");
}
