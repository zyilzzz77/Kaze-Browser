//! The bridge while Zephium is closed, or while something else has its port.
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use zephium_browser_mcp::bridge::{Connection, Problem, Source, Wake};
use zephium_browser_mcp::Token;

use crate::bridge::{connection, initialize, list_tabs, Agent};
use crate::support::{start, start_as};

/// Knows where Zephium will be, and counts how often it was asked to start it.
struct Asleep {
    answer: Mutex<Result<Connection, Problem>>,
    how: Mutex<Wake>,
    wakes: AtomicUsize,
    woken: Notify,
}

impl Asleep {
    fn at(connection: Connection, how: Wake) -> Arc<Self> {
        Arc::new(Self {
            answer: Mutex::new(Ok(connection)),
            how: Mutex::new(how),
            wakes: AtomicUsize::new(0),
            woken: Notify::new(),
        })
    }

    fn wakes(&self) -> usize {
        self.wakes.load(SeqCst)
    }
}

impl Source for Asleep {
    fn connection(&self) -> Result<Connection, Problem> {
        self.answer.lock().unwrap().clone()
    }

    fn wake(&self) -> Wake {
        self.wakes.fetch_add(1, SeqCst);
        self.woken.notify_one();
        *self.how.lock().unwrap()
    }
}

/// The details of a server that is not there, on a port that was just free.
async fn nobody() -> Connection {
    let running = start().await;
    let connection = connection(&running);
    running.server.stop().await;
    connection
}

fn says(answer: &Value) -> &str {
    answer["error"]["message"].as_str().unwrap()
}

#[tokio::test]
async fn closed_zephium_still_lists_tools_and_wakes_once_for_ten_calls() {
    let address = nobody().await;
    let source = Asleep::at(address.clone(), Wake::Started);
    let mut agent = Agent::new(source.clone());
    let opened = agent.initialize().await;
    assert_eq!(opened["id"], "start");
    assert_eq!(opened["result"]["protocolVersion"], "2025-11-25");
    let listed = agent
        .ask(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
        .await;
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 29);
    assert!(tools.iter().all(|tool| tool["name"] != "browser_evaluate"));
    let pong = agent
        .ask(&json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}))
        .await;
    assert_eq!(pong["result"], json!({}));
    assert_eq!(source.wakes(), 0);

    let coming = {
        let source = source.clone();
        tokio::spawn(async move {
            source.woken.notified().await;
            // Starting a program takes a while.
            tokio::time::sleep(Duration::from_millis(1_200)).await;
            let port = url::Url::parse(&address.url).unwrap().port().unwrap();
            start_as(port, address.token).await
        })
    };
    for id in 10..20 {
        agent.send(&list_tabs(id)).await;
    }
    let mut ids = Vec::new();
    for _ in 10..20 {
        let answer = agent.next().await;
        assert_eq!(answer["result"]["isError"], false, "{answer}");
        ids.push(answer["id"].as_u64().unwrap());
    }
    ids.sort_unstable();
    assert_eq!(ids, (10..20).collect::<Vec<_>>());
    assert_eq!(source.wakes(), 1);
    // All of them share the session the agent asked for at the start.
    let running = coming.await.unwrap();
    let clients = running.server.clients();
    assert_eq!(clients.len(), 1);
    assert_eq!(clients[0].client, "piped");
}

#[tokio::test]
async fn disabled_never_wakes() {
    let source = Asleep::at(nobody().await, Wake::Started);
    for (problem, sentence) in [
        (Problem::Disabled, "turn it on"),
        (Problem::Disconnected, "connect it again"),
    ] {
        *source.answer.lock().unwrap() = Err(problem);
        let mut agent = Agent::new(source.clone());
        assert!(says(&agent.ask(&initialize("2025-11-25")).await).contains(sentence));
        assert!(says(&agent.ask(&list_tabs(1)).await).contains(sentence));
    }
    // Turned off after the agent was opened.
    *source.answer.lock().unwrap() = Ok(nobody().await);
    let mut agent = Agent::new(source.clone());
    assert!(agent.initialize().await["result"].is_object());
    *source.answer.lock().unwrap() = Err(Problem::Disabled);
    assert!(says(&agent.ask(&list_tabs(1)).await).contains("turn it on"));
    assert_eq!(source.wakes(), 0);
}

#[tokio::test]
async fn just_closed_is_not_reopened() {
    let running = start().await;
    let source = Asleep::at(connection(&running), Wake::Started);
    let mut agent = Agent::new(source.clone());
    agent.initialize().await;
    assert_eq!(agent.ask(&list_tabs(1)).await["id"], 1);
    running.server.stop().await;
    let answer = agent.ask(&list_tabs(2)).await;
    assert!(says(&answer).contains("closed a moment ago"), "{answer}");
    let listed = agent
        .ask(&json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}))
        .await;
    assert!(listed["result"]["tools"].is_array());
    assert_eq!(source.wakes(), 0);
}

/// An agent that never used the browser, or not for a while, cannot tell by
/// itself that the person has just closed it. The source can.
#[tokio::test]
async fn an_agent_that_was_not_there_hears_too_that_it_was_just_closed() {
    let source = Asleep::at(nobody().await, Wake::JustClosed);
    let mut agent = Agent::new(source.clone());
    agent.initialize().await;
    let answer = agent.ask(&list_tabs(1)).await;
    assert!(says(&answer).contains("closed a moment ago"), "{answer}");
    // It is asked again each time, not only after a pause between starts.
    *source.how.lock().unwrap() = Wake::Failed;
    let answer = agent.ask(&list_tabs(2)).await;
    assert!(says(&answer).contains("could not be started"), "{answer}");
    assert_eq!(source.wakes(), 2);
}

/// The clock is paused, so it jumps ahead whenever everything waits.
#[tokio::test(start_paused = true)]
async fn a_slow_start_is_waited_for_once_and_tried_again_after_a_minute() {
    let source = Asleep::at(nobody().await, Wake::Started);
    let mut agent = Agent::new(source.clone());
    agent.initialize().await;
    let began = tokio::time::Instant::now();
    for id in 0..4 {
        agent.send(&list_tabs(id)).await;
    }
    for _ in 0..4 {
        let answer = agent.next_within(Duration::from_secs(60)).await;
        assert!(says(&answer).contains("is starting"));
    }
    assert!(began.elapsed() >= Duration::from_secs(20));
    assert!(began.elapsed() < Duration::from_secs(55));
    assert_eq!(source.wakes(), 1);
    // Soon after, the answer is quick and starts nothing.
    let soon = tokio::time::Instant::now();
    assert!(says(&agent.ask(&list_tabs(5)).await).contains("is starting"));
    assert!(soon.elapsed() < Duration::from_secs(10));
    assert_eq!(source.wakes(), 1);
    for (how, sentence, wakes) in [
        (Wake::No, "start Zephium", 2),
        (Wake::Failed, "could not be started", 3),
    ] {
        *source.how.lock().unwrap() = how;
        tokio::time::sleep(Duration::from_secs(61)).await;
        assert!(says(&agent.ask(&list_tabs(6)).await).contains(sentence));
        assert!(says(&agent.ask(&list_tabs(7)).await).contains(sentence));
        assert_eq!(source.wakes(), wakes);
    }
}

#[tokio::test]
async fn a_call_without_an_initialize_starts_nothing() {
    let source = Asleep::at(nobody().await, Wake::Started);
    let mut agent = Agent::new(source.clone());
    assert!(agent.ask(&list_tabs(1)).await["error"].is_object());
    assert_eq!(source.wakes(), 0);
}

#[tokio::test]
async fn a_stranger_on_the_port_never_sees_the_token() {
    let proof = "A".repeat(43);
    for (answer, sentence) in [
        (
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}".to_owned(),
            "Another program",
        ),
        (
            "HTTP/1.1 204 No Content\r\n\r\n".to_owned(),
            "Another program",
        ),
        (
            format!("HTTP/1.1 204 No Content\r\nx-zephium-proof: {proof}\r\n\r\n"),
            "Another program",
        ),
        (
            "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n".to_owned(),
            "disconnected",
        ),
        (String::new(), "did not answer"),
    ] {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let token = Token::generate().unwrap();
        let address = Connection {
            url: format!("http://{}/mcp", listener.local_addr().unwrap()),
            token: token.clone(),
        };
        let heard = Arc::new(Mutex::new(Vec::new()));
        let stranger = {
            let heard = heard.clone();
            tokio::spawn(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    let (heard, answer) = (heard.clone(), answer.clone());
                    tokio::spawn(async move {
                        let mut bytes = [0u8; 4096];
                        // Answers whatever comes, as often as it comes.
                        while let Ok(read @ 1..) = stream.read(&mut bytes).await {
                            heard.lock().unwrap().extend_from_slice(&bytes[..read]);
                            if answer.is_empty() {
                                return;
                            }
                            let _ = stream.write_all(answer.as_bytes()).await;
                        }
                    });
                }
            })
        };
        let source = Asleep::at(address, Wake::Started);
        let mut agent = Agent::new(source.clone());
        for message in [initialize("2025-11-25"), list_tabs(1)] {
            let refused = agent.ask(&message).await;
            assert!(says(&refused).contains(sentence), "{refused}");
        }
        agent.input.shutdown().await.unwrap();
        agent.bridge.await.unwrap().unwrap();
        stranger.abort();
        let heard = String::from_utf8(heard.lock().unwrap().clone()).unwrap();
        assert!(heard.starts_with("GET /hello HTTP/1.1"), "{heard}");
        assert!(!heard.contains(token.expose()));
        for private in ["zph_mcp_", "uthorization", "initialize", "tools/call"] {
            assert!(!heard.contains(private), "{private}");
        }
        assert_eq!(source.wakes(), 0);
    }
}
