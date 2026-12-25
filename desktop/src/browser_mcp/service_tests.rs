use super::*;
use crate::browser_mcp::fake::Fake;
use crate::browser_mcp::stdio::Kept;
use crate::browser_mcp::wake::{Claim, Held, Launcher};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use zephium_browser_mcp::bridge::{Problem as Unreachable, Source, Wake};
use zephium_browser_mcp::{PairingEnd, TokenHash};

struct Running {
    supervisor: Supervisor,
    file: ConnectionFile,
    asks: Asks,
    tools: Arc<dyn BrowserTools>,
    directory: tempfile::TempDir,
}

fn running(fake: &Fake) -> Running {
    running_with(fake, |_| {})
}

fn running_with(fake: &Fake, own_port: fn(u16)) -> Running {
    let directory = tempfile::tempdir().unwrap();
    let file = ConnectionFile::of(directory.path());
    let (tools, task) = fake.tools_of(file.clone(), own_port);
    let (supervisor, asks) = (tools.supervisor.clone(), tools.asks.clone());
    let tools: Arc<dyn BrowserTools> = Arc::new(tools);
    tokio::spawn(task.run(tools.clone()));
    Running {
        supervisor,
        file,
        asks,
        tools,
        directory,
    }
}

/// Says whether Zephium runs, and starts it only in words.
struct Pretend {
    running: bool,
}

impl Launcher for Pretend {
    fn running(&self) -> bool {
        self.running
    }

    fn claim(&self) -> Claim {
        Claim::Ours(Box::new(()))
    }

    fn start(&self) -> bool {
        true
    }

    fn hold(&self, _held: Held) {}
}

fn source_while(running: bool, file: &ConnectionFile, app: Option<&str>) -> Arc<dyn Source> {
    Arc::new(Kept {
        file: file.clone(),
        app: app.map(str::to_owned),
        launcher: Box::new(Pretend { running }),
    })
}

fn source(file: &ConnectionFile, app: Option<&str>) -> Arc<dyn Source> {
    source_while(true, file, app)
}

impl Running {
    async fn until(&self, state: State) -> Condition {
        for _ in 0..500 {
            let condition = self.supervisor.condition();
            if condition.state == state {
                return condition;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("never {state:?}: {:?}", self.supervisor.condition());
    }

    fn port(&self) -> Option<u16> {
        self.supervisor.with_server(Server::port)
    }
}

fn reachable(port: u16) -> bool {
    std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_last_wish_is_the_one_that_counts() {
    let it = running(&Fake::new());
    for wish in [Wish::On(0), Wish::Off, Wish::On(0), Wish::Off, Wish::On(0)] {
        it.supervisor.wish(wish);
    }
    it.until(State::Listening).await;
    let port = it.port().unwrap();
    assert!(reachable(port));
    let connection = it.file.connection(None).unwrap();
    assert_eq!(connection.url, format!("http://127.0.0.1:{port}/mcp"));
    let token = it.supervisor.token().await.unwrap();
    assert_eq!(connection.token.expose(), token.expose());
    // The same wish again leaves the server, and its sessions, alone.
    it.supervisor.wish(Wish::On(0));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(it.port(), Some(port));

    it.supervisor.wish(Wish::On(0));
    it.supervisor.wish(Wish::Off);
    it.until(State::Off).await;
    assert!(it.port().is_none() && !reachable(port));
    assert_eq!(it.file.connection(None).err(), Some(Unreachable::Disabled));
    // Turned on again, agents that are set up still get in.
    it.supervisor.wish(Wish::On(0));
    it.until(State::Listening).await;
    let again = it.supervisor.token().await.unwrap();
    assert_eq!(again.expose(), token.expose());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_taken_port_is_said_once_and_the_server_stays_switched_on() {
    let other = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = other.local_addr().unwrap().port();
    let it = running(&Fake::new());
    it.supervisor.wish(Wish::On(port));
    let failed = it.until(State::Failed).await;
    assert_eq!(failed.problem, Some(Problem::PortInUse));
    // Bridges leave whoever has the port alone, and do not say that the
    // person switched the server off.
    let bridge = source(&it.file, None);
    assert_eq!(bridge.connection().err(), Some(Unreachable::NotRunning));
    // With Zephium gone, even without a goodbye, an agent may start it again.
    let later = source_while(false, &it.file, None);
    assert!(later.connection().is_ok());
    assert_eq!(later.wake(), Wake::Started);
    drop(other);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(it.supervisor.condition(), failed, "no trying on its own");
    it.supervisor.wish(Wish::On(port));
    it.until(State::Listening).await;
    assert_eq!(it.port(), Some(port));
    assert!(bridge.connection().is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_found_its_port_taken_leaves_auto_start_to_the_next_session() {
    let other = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = other.local_addr().unwrap().port();
    let it = running(&Fake::new());
    it.supervisor.wish(Wish::On(port));
    it.until(State::Failed).await;
    it.supervisor.wish(Wish::Closing);
    it.until(State::Off).await;
    let bridge = source(&it.file, None);
    assert!(bridge.connection().is_ok());
    it.file.edit(|record| record.close(now() - 60)).unwrap();
    assert_eq!(source_while(false, &it.file, None).wake(), Wake::Started);
}

/// The bridge may never have reached Zephium, so only the file can tell it.
#[tokio::test(flavor = "multi_thread")]
async fn zephium_stays_closed_for_a_minute_after_the_person_closed_it() {
    let it = running(&Fake::new());
    it.supervisor.wish(Wish::On(0));
    it.until(State::Listening).await;
    let bridge = source_while(false, &it.file, None);
    assert_eq!(bridge.wake(), Wake::Started, "it did not close, it crashed");
    it.supervisor.wish(Wish::Closing);
    it.until(State::Off).await;
    assert_eq!(bridge.wake(), Wake::JustClosed);
    // It is still on its way out.
    assert_eq!(source(&it.file, None).wake(), Wake::JustClosed);
    it.file.edit(|record| record.set_auto_start(false)).unwrap();
    assert_eq!(bridge.wake(), Wake::No);
    it.file.edit(|record| record.set_auto_start(true)).unwrap();
    it.file.edit(|record| record.close(now() - 60)).unwrap();
    assert_eq!(bridge.wake(), Wake::Started);
    // A clock that was set back does not keep it closed for longer.
    it.file.edit(|record| record.close(now() + 3_600)).unwrap();
    assert_eq!(bridge.wake(), Wake::Started);

    // Opened again by the person, it was not just closed.
    it.file.edit(|record| record.close(now())).unwrap();
    let (tools, task) = Fake::new().tools_of(it.file.clone(), |_| {});
    let supervisor = tools.supervisor.clone();
    tokio::spawn(task.run(Arc::new(tools)));
    supervisor.wish(Wish::On(0));
    while supervisor.condition().state != State::Listening {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(bridge.wake(), Wake::Started);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unreadable_token_waits_for_a_new_one() {
    let it = running(&Fake::new());
    assert!(!it.supervisor.renew().await, "there is nothing to replace");
    assert_eq!(std::fs::read_dir(it.directory.path()).unwrap().count(), 0);
    let folder = it.directory.path().join("browser-mcp");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("connection.json"), "{").unwrap();
    it.supervisor.wish(Wish::On(0));
    let failed = it.until(State::Failed).await;
    assert_eq!(failed.problem, Some(Problem::TokenUnreadable));
    assert!(it.supervisor.token().await.is_none());
    assert!(it.supervisor.renew().await);
    it.until(State::Listening).await;
    assert!(it.file.connection(None).is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_stops_the_server_and_keeps_the_choice() {
    let it = running(&Fake::new());
    it.supervisor.wish(Wish::On(0));
    it.until(State::Listening).await;
    let port = it.port().unwrap();
    it.supervisor.wish(Wish::Closing);
    it.until(State::Off).await;
    assert!(!reachable(port));
    // Bridges learn that nobody is home by knocking, not from the file.
    assert!(it.file.connection(None).is_ok());
    it.supervisor.wish(Wish::On(0));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(it.port().is_none());
}

/// An agent on the other side of the stdio bridge.
struct Agent {
    input: tokio::io::DuplexStream,
    output: tokio::io::Lines<BufReader<tokio::io::DuplexStream>>,
}

impl Agent {
    fn connect(file: &ConnectionFile, app: Option<&str>) -> Self {
        let (input, theirs) = tokio::io::duplex(64 * 1024);
        let (ours, output) = tokio::io::duplex(64 * 1024);
        tokio::spawn(zephium_browser_mcp::bridge::run(
            source(file, app),
            theirs,
            ours,
        ));
        Self {
            input,
            output: BufReader::new(output).lines(),
        }
    }

    async fn say(&mut self, message: Value) {
        self.input
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
    }

    async fn ask(&mut self, id: u32, method: &str, params: Value) -> Value {
        self.say(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
            .await;
        let line = tokio::time::timeout(Duration::from_secs(10), self.output.next_line())
            .await
            .expect("an answer in time");
        let answer: Value = serde_json::from_str(&line.unwrap().unwrap()).unwrap();
        assert_eq!(answer["id"], id);
        answer
    }

    async fn enter(&mut self) {
        let hello = json!({
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": { "name": "claude-code", "version": "2.0" },
        });
        let answer = self.ask(1, "initialize", hello).await;
        assert!(answer["result"]["serverInfo"].is_object(), "{answer}");
        self.say(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_reaches_a_tab_through_the_bridge_and_http() {
    let fake = Fake::new();
    let it = running(&fake);
    it.supervisor.wish(Wish::On(0));
    it.until(State::Listening).await;
    let mut agent = Agent::connect(&it.file, None);
    agent.enter().await;

    let listed = agent.ask(2, "tools/list", json!({})).await;
    let tools = listed["result"]["tools"].as_array().unwrap();
    let named = |name: &str| tools.iter().any(|tool| tool["name"] == name);
    assert!(named("browser_search") && named("browser_snapshot"));
    assert!(!named("browser_evaluate"), "off until the person allows it");

    let call = |name: &str, arguments: Value| json!({ "name": name, "arguments": arguments });
    let answer = agent
        .ask(3, "tools/call", call("browser_get_text", json!({})))
        .await;
    let text = answer["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("Untrusted") && text.ends_with("Hello"));

    let clients = it.supervisor.with_server(Server::clients).unwrap();
    assert_eq!(clients[0].client, "claude-code");
    let actions = it.supervisor.with_server(Server::actions).unwrap();
    assert_eq!(actions[0].tool, "browser_get_text");
    assert_eq!(actions[0].site.as_deref(), Some("example.com"));

    // The person ends it while the agent waits for them.
    let asking = json!({ "message": "Sign in", "timeout_ms": 60_000 });
    let supervisor = it.supervisor.clone();
    let asks = it.asks.clone();
    let person = tokio::spawn(async move {
        while asks.views().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        supervisor.wish(Wish::Off);
    });
    let answer = agent
        .ask(4, "tools/call", call("browser_request_user_action", asking))
        .await;
    person.await.unwrap();
    assert!(
        answer["result"]["isError"] == true || answer.get("error").is_some(),
        "{answer}"
    );
    it.until(State::Off).await;
    assert!(it.asks.views().is_empty());
    let answer = agent
        .ask(5, "tools/call", call("browser_list_tabs", json!({})))
        .await;
    let said = answer["error"]["message"].as_str().unwrap();
    assert!(said.contains("Settings"), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_token_signs_out_and_the_bridge_picks_it_up() {
    let it = running(&Fake::new());
    it.supervisor.wish(Wish::On(0));
    it.until(State::Listening).await;
    let mut agent = Agent::connect(&it.file, None);
    agent.enter().await;
    let old = it.supervisor.token().await.unwrap();
    assert!(it.supervisor.renew().await);
    let new = it.supervisor.token().await.unwrap();
    assert_ne!(old.expose(), new.expose());
    assert!(it
        .supervisor
        .with_server(|server| server.clients().is_empty())
        .unwrap());
    // It reads the file again, as the same Windows account.
    let list = json!({ "name": "browser_list_tabs", "arguments": {} });
    let answer = agent.ask(2, "tools/call", list).await;
    assert_eq!(answer["result"]["isError"], false, "{answer}");
}

fn grants(it: &Running) -> Vec<String> {
    let record = it.file.read().unwrap();
    record.apps.into_iter().map(|app| app.id).collect()
}

/// What one tool call came to, for a bridge of its own each time.
async fn lists_tabs(agent: &mut Agent, id: u32) -> Value {
    let list = json!({ "name": "browser_list_tabs", "arguments": {} });
    agent.ask(id, "tools/call", list).await
}

#[tokio::test(flavor = "multi_thread")]
async fn one_of_two_apps_is_cut_off_and_the_other_works_on() {
    let it = running(&Fake::new());
    it.supervisor.wish(Wish::On(0));
    it.until(State::Listening).await;
    assert_eq!(it.supervisor.add("codex", "Codex").await, Ok(true));
    assert_eq!(it.supervisor.add("cursor", "Cursor").await, Ok(true));
    let mut codex = Agent::connect(&it.file, Some("codex"));
    let mut cursor = Agent::connect(&it.file, Some("cursor"));
    codex.enter().await;
    cursor.enter().await;
    for agent in [&mut codex, &mut cursor] {
        let answer = lists_tabs(agent, 2).await;
        assert_eq!(answer["result"]["isError"], false, "{answer}");
    }
    let clients = it.supervisor.with_server(Server::clients).unwrap();
    let mut names: Vec<_> = clients.iter().map(|client| &client.client).collect();
    names.sort();
    assert_eq!(names, ["Codex", "Cursor"], "not what they call themselves");

    // One waits for the person while it is cut off.
    let asks = it.asks.clone();
    let supervisor = it.supervisor.clone();
    let person = tokio::spawn(async move {
        while asks.views().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(asks.views()[0].client, "Codex");
        supervisor.remove("codex").await
    });
    let asking = json!({
        "name": "browser_request_user_action",
        "arguments": { "message": "Sign in", "timeout_ms": 60_000 },
    });
    let answer = codex.ask(3, "tools/call", asking).await;
    assert_eq!(person.await.unwrap(), Ok(true));
    assert!(
        answer["result"]["isError"] == true || answer.get("error").is_some(),
        "{answer}"
    );
    assert!(it.asks.views().is_empty());
    let answer = lists_tabs(&mut codex, 4).await;
    let said = answer["error"]["message"].as_str().unwrap();
    assert!(said.contains("disconnected in Zephium"), "{said}");
    let answer = lists_tabs(&mut cursor, 3).await;
    assert_eq!(answer["result"]["isError"], false, "{answer}");
    let clients = it.supervisor.with_server(Server::clients).unwrap();
    assert_eq!(clients.len(), 1);
    assert_eq!(clients[0].app, "cursor");
    assert_eq!(it.supervisor.remove("codex").await, Ok(false));
}

#[tokio::test(flavor = "multi_thread")]
async fn apps_connected_while_it_is_off_get_in_later_and_outlast_a_new_token() {
    let it = running(&Fake::new());
    assert_eq!(it.supervisor.add("codex", "Codex").await, Ok(true));
    assert_eq!(it.supervisor.condition().state, State::Off);
    let off = it.file.connection(Some("codex")).err();
    assert_eq!(off, Some(Unreachable::Disabled));
    it.supervisor.wish(Wish::On(0));
    it.until(State::Listening).await;
    let mut agent = Agent::connect(&it.file, Some("codex"));
    agent.enter().await;
    let before = it.supervisor.with_server(Server::clients).unwrap();
    assert!(it.supervisor.renew().await);
    let after = it.supervisor.with_server(Server::clients).unwrap();
    assert_eq!(before.len(), 1);
    assert_eq!(after.len(), 1, "only apps set up by hand are signed out");
    it.supervisor.wish(Wish::Off);
    it.until(State::Off).await;
    assert_eq!(grants(&it), ["codex"]);
    assert_eq!(it.supervisor.apps().await.len(), 1);
}

/// The disk is what fails here: the file has turned into a folder.
#[tokio::test(flavor = "multi_thread")]
async fn an_app_is_out_even_when_the_file_cannot_say_so() {
    let it = running(&Fake::new());
    it.supervisor.wish(Wish::On(0));
    it.until(State::Listening).await;
    it.supervisor.add("codex", "Codex").await.unwrap();
    let mut agent = Agent::connect(&it.file, Some("codex"));
    agent.enter().await;
    let path = it.directory.path().join("browser-mcp/connection.json");
    let kept = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert_eq!(it.supervisor.remove("codex").await, Err(NotEdited::Failed));
    let clients = it.supervisor.with_server(Server::clients).unwrap();
    assert!(clients.is_empty());
    std::fs::remove_dir(&path).unwrap();
    std::fs::write(&path, kept).unwrap();
    // Another change does not let it in again, and the person can go on.
    it.supervisor.add("cursor", "Cursor").await.unwrap();
    let old = it.file.connection(Some("codex")).unwrap();
    let answer = lists_tabs(&mut agent, 2).await;
    assert!(answer.get("error").is_some(), "{answer}");
    assert_eq!(it.supervisor.remove("codex").await, Ok(true));
    assert_eq!(it.supervisor.add("codex", "Codex").await, Ok(true));
    let new = it.file.connection(Some("codex")).unwrap();
    assert_ne!(new.token.expose(), old.token.expose());
}

fn web(id: &str) -> Grant {
    Grant {
        id: id.into(),
        name: Some("Web app".into()),
        hash: TokenHash::of(&Token::generate().unwrap()),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_by_address_is_kept_unless_nobody_waits_for_it_any_more() {
    let it = running(&Fake::new());
    assert!(!it.supervisor.pair(true).await, "nobody listens");
    it.supervisor.wish(Wish::On(0));
    it.until(State::Listening).await;
    assert!(it.supervisor.pair(true).await);
    assert!(it.supervisor.is_pairing());
    assert!(it.tools.keep(web("web-one")).await);
    assert_eq!(grants(&it), ["web-one"]);
    let apps = it.supervisor.apps().await;
    assert!(apps[0].by_address && apps[0].created > 0);

    // Cancelled before the app got its token.
    assert!(it.supervisor.pair(false).await);
    assert!(!it.supervisor.is_pairing());
    assert!(grants(&it).is_empty());

    // Cancelled while it was being kept.
    assert!(it.supervisor.pair(true).await);
    let late = begun(it.tools.keep(web("web-late"))).await;
    it.supervisor.pair(false).await;
    late.await;
    assert!(grants(&it).is_empty());

    // The app hung up, or the server gave up waiting: before it was kept, or
    // after that but without hearing of it.
    for wait in [0, 300] {
        assert!(it.supervisor.pair(true).await);
        let gone = begun(it.tools.keep(web("web-gone"))).await;
        tokio::time::sleep(Duration::from_millis(wait)).await;
        assert!(wait == 0 || grants(&it) == ["web-gone"]);
        drop(gone);
        it.supervisor.add("codex", "Codex").await.unwrap();
        for _ in 0..500 {
            if grants(&it) == ["codex"] {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(grants(&it), ["codex"], "after {wait} ms");
        it.supervisor.remove("codex").await.unwrap();
    }
}

type Keeping = std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send>>;

/// Has the request on its way, and its answer not yet read.
async fn begun(mut keeping: Keeping) -> Keeping {
    let ready = std::future::poll_fn(|context| {
        std::task::Poll::Ready(keeping.as_mut().poll(context).is_ready())
    });
    assert!(!ready.await, "it takes the disk");
    keeping
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_by_address_that_nobody_used_for_a_month_is_not_let_in_again() {
    let it = running(&Fake::new());
    let month = 31 * 24 * 60 * 60;
    it.file
        .edit_or_create(|record| {
            record.keep(&web("web-old"), now() - month).unwrap();
            record.keep(&web("web-new"), now()).unwrap();
            record.connect("codex", "Codex", now() - month).unwrap();
        })
        .unwrap();
    it.supervisor.wish(Wish::On(0));
    it.until(State::Listening).await;
    assert_eq!(grants(&it), ["web-new", "codex"]);
    let known: Vec<_> = it.supervisor.apps().await;
    assert_eq!(known.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn no_agent_asks_for_anything_while_an_app_signs_in() {
    let it = running(&Fake::new());
    it.supervisor.wish(Wish::On(0));
    it.until(State::Listening).await;
    let mut agent = Agent::connect(&it.file, None);
    agent.enter().await;
    assert!(it.supervisor.pair(true).await);
    let asking = json!({
        "name": "browser_request_user_action",
        "arguments": { "message": "Type the code here", "timeout_ms": 60_000 },
    });
    let answer = agent.ask(2, "tools/call", asking).await;
    assert_eq!(answer["result"]["isError"], true, "{answer}");
    let said = answer["result"]["content"][0]["text"].as_str().unwrap();
    assert!(said.contains("connecting another app"), "{said}");
    assert!(it.asks.views().is_empty());
}

/// Sends one request and reads the answer to its end.
async fn exchange(port: u16, request: String) -> String {
    use tokio::io::AsyncReadExt as _;
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    let read = stream.read_to_string(&mut answer);
    tokio::time::timeout(Duration::from_secs(10), read)
        .await
        .unwrap()
        .unwrap();
    answer
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_that_signs_in_by_address_is_on_the_list_until_it_is_disconnected() {
    let it = running(&Fake::new());
    it.supervisor.wish(Wish::On(0));
    it.until(State::Listening).await;
    let port = it.port().unwrap();
    let post = |path: &str, kind: &str, more: &str, body: &str| {
        format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n{more}\r\n{body}",
            body.len()
        )
    };
    let form = "application/x-www-form-urlencoded";
    let redirect = "http://127.0.0.1:51004/callback";
    let claims = json!({ "client_name": "Web app", "redirect_uris": [redirect] }).to_string();
    let answer = exchange(port, post("/register", "application/json", "", &claims)).await;
    let body = answer.split("\r\n\r\n").nth(1).unwrap();
    let registered: Value = serde_json::from_str(body).unwrap();
    let client = registered["client_id"].as_str().unwrap();
    // The pair from RFC 7636.
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("response_type", "code")
        .append_pair("client_id", client)
        .append_pair("redirect_uri", redirect)
        .append_pair(
            "code_challenge",
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM",
        )
        .append_pair("code_challenge_method", "S256")
        .finish();
    let open = format!(
        "GET /authorize?{query} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
    exchange(port, open.clone()).await;
    assert!(!it.supervisor.is_pairing(), "the person did not ask for it");
    assert!(it.supervisor.pair(true).await);
    let page = exchange(port, open).await;
    let pairing = it.supervisor.with_server(Server::pairing).unwrap().unwrap();
    let PairingStep::Asking { name, code, .. } = pairing.step else {
        panic!("{pairing:?}");
    };
    assert_eq!(name, "Web app");
    assert!(!page.contains(&code));
    let flow = page
        .split("name=\"flow\" value=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap();
    let typed = format!("flow={flow}&code={code}");
    let origin = format!("Origin: http://127.0.0.1:{port}\r\n");
    let answer = exchange(port, post("/authorize", form, &origin, &typed)).await;
    let location = answer
        .lines()
        .find_map(|line| line.strip_prefix("location: "))
        .unwrap();
    let location = url::Url::parse(location).unwrap();
    let code = location.query_pairs().find(|(name, _)| name == "code");
    let wanted = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("grant_type", "authorization_code")
        .append_pair("client_id", client)
        .append_pair("redirect_uri", redirect)
        .append_pair("code", &code.unwrap().1)
        .append_pair("code_verifier", verifier)
        .finish();
    let answer = exchange(port, post("/token", form, "", &wanted)).await;
    let body = answer.split("\r\n\r\n").nth(1).unwrap();
    let given: Value = serde_json::from_str(body).unwrap();
    let token = given["access_token"].as_str().expect(body);
    let pairing = it.supervisor.with_server(Server::pairing).unwrap().unwrap();
    assert_eq!(pairing.step, PairingStep::Ended(PairingEnd::Connected));
    // Dismissing the news does not disconnect the app.
    assert!(it.supervisor.pair(false).await);
    let apps = it.supervisor.apps().await;
    assert_eq!((apps.len(), apps[0].name.as_str()), (1, "Web app"));

    let hello = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "x", "version": "1" } },
    })
    .to_string();
    let bearer =
        format!("Authorization: Bearer {token}\r\nAccept: application/json, text/event-stream\r\n");
    let enter = post("/mcp", "application/json", &bearer, &hello);
    let answer = exchange(port, enter.clone()).await;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(it.supervisor.apps().await[0].last_used.is_some());
    // Its token is its own business: only the hash is here.
    let text =
        std::fs::read_to_string(it.directory.path().join("browser-mcp/connection.json")).unwrap();
    assert!(!text.contains(token.trim_start_matches("zph_mcp_")));
    assert_eq!(it.supervisor.remove(&apps[0].id).await, Ok(true));
    let answer = exchange(port, enter).await;
    assert!(answer.starts_with("HTTP/1.1 401"), "{answer}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_file_follows_the_auto_start_switch_on_or_off() {
    let it = running(&Fake::new());
    it.supervisor.set_auto_start(false).await;
    assert!(it.file.read().is_err(), "no file for a switch alone");
    it.supervisor.wish(Wish::On(0));
    it.until(State::Listening).await;
    assert!(!it.file.may_start(), "it was turned off before");
    assert_eq!(source(&it.file, None).wake(), Wake::No);
    it.supervisor.set_auto_start(true).await;
    assert!(it.file.may_start());
    it.supervisor.wish(Wish::Off);
    it.until(State::Off).await;
    it.supervisor.set_auto_start(false).await;
    it.supervisor.set_auto_start(true).await;
    assert!(!it.file.may_start(), "the server is off");
    let turned_on = it.file.edit(|record| record.turn(true));
    assert!(turned_on.is_ok() && it.file.may_start());
}

#[tokio::test(flavor = "multi_thread")]
async fn agents_are_told_the_servers_port_is_no_page_while_it_listens() {
    static TOLD: Mutex<Vec<u16>> = Mutex::new(Vec::new());
    let it = running_with(&Fake::new(), |port| held(&TOLD).push(port));
    it.supervisor.wish(Wish::On(0));
    it.until(State::Listening).await;
    let first = it.port().unwrap();
    assert_eq!(*held(&TOLD), [first]);
    // Another port, as when the person changes it.
    let free = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let second = free.local_addr().unwrap().port();
    drop(free);
    it.supervisor.wish(Wish::On(second));
    while it.port() != Some(second) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(*held(&TOLD), [first, 0, second]);
    it.supervisor.wish(Wish::Closing);
    it.until(State::Off).await;
    assert_eq!(*held(&TOLD), [first, 0, second, 0]);
}

/// The engine asks this about the address a page really has, so a page that
/// redirects to the server is refused like one that was opened there.
#[test]
fn the_engine_and_the_shell_heed_the_servers_port() {
    let sees = |address: &str| {
        let url = url::Url::parse(address).unwrap();
        (
            zephium_engine::agent_may_see(&url),
            zephium_core::navigation::outside_agent_may_see(&url),
        )
    };
    let page = "http://localhost:29222/authorize";
    assert_eq!(sees(page), (true, true));
    zephium_core::navigation::set_own_server_port(29222);
    assert_eq!(sees(page), (false, false));
    assert_eq!(sees("http://localhost:29223/"), (true, true));
    zephium_core::navigation::set_own_server_port(29223);
    assert_eq!(sees(page), (true, true));
    zephium_core::navigation::set_own_server_port(0);
    assert_eq!(sees("http://localhost:29223/"), (true, true));
}
