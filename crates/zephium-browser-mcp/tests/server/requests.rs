//! Who gets in, and with what.
use std::net::{Ipv4Addr, SocketAddr, TcpListener, UdpSocket};
use std::sync::atomic::Ordering::SeqCst;
use std::time::Duration;

use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use zephium_browser_mcp::{Server, StartError, Token};

use crate::support::{exchange, fake, manual, read_response, start, start_on, until};

#[tokio::test]
async fn it_listens_on_loopback_only() {
    let running = start().await;
    let port = running.port();
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_ok());
    // The address other computers would use. Nothing is sent to find it.
    let probe = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    if probe.connect(("192.0.2.1", 9)).is_ok() {
        let own = probe.local_addr().unwrap().ip();
        if !own.is_loopback() {
            let outside = TcpStream::connect(SocketAddr::new(own, port));
            let reached = tokio::time::timeout(Duration::from_secs(5), outside).await;
            assert!(!matches!(reached, Ok(Ok(_))), "reachable from outside");
        }
    }
}

#[tokio::test]
async fn a_taken_port_is_reported_and_cannot_be_shared() {
    let other = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = other.local_addr().unwrap().port();
    let result = Server::start(port, manual(&Token::generate().unwrap()), fake()).await;
    assert_eq!(result.err(), Some(StartError::PortInUse));

    let running = start().await;
    let result = Server::start(running.port(), manual(&Token::generate().unwrap()), fake()).await;
    assert_eq!(result.err(), Some(StartError::PortInUse));
    // The way another program would take over a port on Windows.
    #[cfg(windows)]
    {
        use socket2::{Domain, Socket, Type};
        let thief = Socket::new(Domain::IPV4, Type::STREAM, None).unwrap();
        thief.set_reuse_address(true).unwrap();
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, running.port()));
        assert!(thief.bind(&address.into()).is_err());
    }
}

/// A POST with these lines instead of the usual head.
fn custom(lines: &str) -> String {
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    format!(
        "{lines}Content-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

#[tokio::test]
async fn checks_come_in_order() {
    let running = start().await;
    let port = running.port();
    let token = running.token.expose();
    let wrong = Token::generate().unwrap();
    let wrong = wrong.expose();
    let host = format!("Host: 127.0.0.1:{port}\r\n");
    let auth = format!("Authorization: Bearer {token}\r\n");
    let post = "POST /mcp HTTP/1.1\r\n";
    let cases = [
        // The host, before everything else.
        (403, format!("{post}{auth}")),
        (403, format!("{post}Host: 127.0.0.1\r\n{auth}")),
        (403, format!("{post}Host: evil.example:{port}\r\n{auth}")),
        (403, format!("{post}Host: 127.0.0.1:1\r\n{auth}")),
        (
            403,
            format!("{post}Host: 127.0.0.1:{port}.evil.example\r\n{auth}"),
        ),
        (403, format!("{post}{host}{host}{auth}")),
        (
            403,
            format!("POST /other HTTP/1.1\r\nHost: evil.example\r\n{auth}"),
        ),
        (
            403,
            format!("POST http://evil.example/mcp HTTP/1.1\r\n{host}{auth}"),
        ),
        // Then any origin, also its own and also with the right token.
        (
            403,
            format!("{post}{host}Origin: http://127.0.0.1:{port}\r\n{auth}"),
        ),
        (403, format!("{post}{host}Origin: null\r\n{auth}")),
        (
            403,
            format!("POST /other HTTP/1.1\r\n{host}Origin: https://evil.example\r\n"),
        ),
        // Then the path, without the token.
        (404, format!("POST / HTTP/1.1\r\n{host}")),
        (404, format!("POST /mcp/ HTTP/1.1\r\n{host}")),
        (
            404,
            format!("GET /.well-known/openid-configuration HTTP/1.1\r\n{host}"),
        ),
        // Then the token, before the method.
        (401, format!("{post}{host}")),
        (401, format!("GET /mcp HTTP/1.1\r\n{host}")),
        (
            401,
            format!("{post}{host}Authorization: Bearer {wrong}\r\n"),
        ),
        (401, format!("{post}{host}Authorization: {token}\r\n")),
        (401, format!("{post}{host}Authorization: Basic {token}\r\n")),
        (401, format!("{post}{host}Authorization: Bearer\r\n")),
        (
            401,
            format!("{post}{host}Authorization: Bearer {token}x\r\n"),
        ),
        (401, format!("{post}{host}{auth}{auth}")),
        // Let in, and only then told that a session is missing.
        (400, format!("{post}{host}{auth}")),
        (400, format!("{post}Host: localhost:{port}\r\n{auth}")),
        (
            400,
            format!("{post}{host}authorization: bearer {token}\r\n"),
        ),
    ];
    for (status, lines) in cases {
        let response = exchange(port, custom(&lines).as_bytes()).await;
        assert_eq!(response.status, status, "{lines}");
        assert!(
            !response
                .head
                .to_ascii_lowercase()
                .contains("access-control"),
            "{lines}"
        );
        assert!(!response.body.contains(token));
        if status == 401 {
            let name = response.header("www-authenticate").unwrap();
            let expected = format!("Bearer resource_metadata=\"http://127.0.0.1:{port}/.well-known/oauth-protected-resource/mcp\"");
            assert_eq!(name, expected);
        }
    }
    assert!(running.browser.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn every_route_checks_host_first() {
    let running = start().await;
    let port = running.port();
    assert!(running.server.open_pairing());
    for path in [
        "/mcp",
        "/hello",
        "/token",
        "/register",
        "/authorize",
        "/.well-known/oauth-protected-resource",
        "/.well-known/oauth-protected-resource/mcp",
        "/.well-known/oauth-authorization-server",
        "/",
    ] {
        for method in ["GET", "POST", "DELETE", "OPTIONS"] {
            for host in [
                "",
                "Host: evil.example\r\n",
                "Host: 127.0.0.1\r\n",
                &format!("Host: evil.example:{port}\r\n"),
                &format!("Host: [::1]:{port}\r\n"),
                &format!("Host: LOCALHOST:{port}\r\n"),
                &format!("Host: localhost:{port}\r\nHost: localhost:{port}\r\n"),
            ] {
                let lines = format!("{method} {path} HTTP/1.1\r\n{host}");
                let response = exchange(port, custom(&lines).as_bytes()).await;
                assert_eq!(response.status, 403, "{lines}");
                assert!(response.body.contains("Connect to 127.0.0.1"), "{lines}");
            }
            // An origin is for our own form only, on the one path that has it.
            let lines = format!(
                "{method} {path} HTTP/1.1\r\nHost: localhost:{port}\r\nOrigin: https://evil.example\r\n"
            );
            let response = exchange(port, custom(&lines).as_bytes()).await;
            let other_method = path == "/authorize" && !matches!(method, "GET" | "POST");
            let expected = if other_method { 405 } else { 403 };
            assert_eq!(response.status, expected, "{lines}");
            let head = response.head.to_ascii_lowercase();
            assert!(!head.contains("access-control"), "{lines}");
        }
    }
}

#[tokio::test]
async fn a_preflight_is_refused_without_cors_headers() {
    let running = start().await;
    let request = format!(
        "OPTIONS /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: https://evil.example\r\nAccess-Control-Request-Method: POST\r\nConnection: close\r\n\r\n",
        running.port()
    );
    let response = exchange(running.port(), request.as_bytes()).await;
    assert_eq!(response.status, 403);
    assert!(!response
        .head
        .to_ascii_lowercase()
        .contains("access-control"));
}

#[tokio::test]
async fn a_refused_connection_is_closed() {
    let running = start().await;
    let mut stream = TcpStream::connect(("127.0.0.1", running.port()))
        .await
        .unwrap();
    // Asks to keep the connection, as a browser would.
    stream
        .write_all(b"GET /mcp HTTP/1.1\r\nHost: evil.example\r\nConnection: keep-alive\r\n\r\n")
        .await
        .unwrap();
    assert_eq!(read_response(&mut stream).await.status, 403);
}

#[tokio::test]
async fn other_methods_and_types_are_refused() {
    let running = start().await;
    let port = running.port();
    for method in ["GET", "PUT", "OPTIONS", "PATCH"] {
        let response = exchange(port, running.head(method, "\r\n").as_bytes()).await;
        assert_eq!(response.status, 405, "{method}");
        assert_eq!(response.header("allow"), Some("POST, DELETE"));
    }
    for kind in [
        "",
        "Content-Type: text/plain\r\n",
        "Content-Type: application/jsonp\r\n",
        "Content-Type: application/json\r\nContent-Encoding: gzip\r\n",
    ] {
        let request = running.head("POST", &format!("{kind}Content-Length: 2\r\n\r\n{{}}"));
        let response = exchange(port, request.as_bytes()).await;
        assert_eq!(response.status, 415, "{kind}");
    }
    let request = running.head(
        "POST",
        "Content-Type: Application/JSON; charset=utf-8\r\nContent-Length: 1\r\n\r\n{",
    );
    let response = exchange(port, request.as_bytes()).await;
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["error"]["code"], -32700);
}

#[tokio::test]
async fn a_body_over_one_mebibyte_is_refused() {
    let running = start().await;
    let session = running.session().await;
    let padded = |size: usize| {
        let start = r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":{"x":""#;
        let end = r#""}}"#;
        format!("{start}{}{end}", "x".repeat(size - start.len() - end.len()))
    };
    let limit = 1024 * 1024;
    let request = running.post_bytes(Some(&session), &padded(limit));
    let fits = exchange(running.port(), request.as_bytes()).await;
    assert_eq!(fits.status, 200);
    let request = running.post_bytes(Some(&session), &padded(limit + 1));
    let over = exchange(running.port(), request.as_bytes()).await;
    assert_eq!(over.status, 413);

    // Without a length, the same limit counts what arrives.
    let head = running.head(
        "POST",
        "Content-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n",
    );
    let request = format!("{head}{:x}\r\n{}\r\n", limit + 1, "x".repeat(limit + 1));
    let chunked = exchange(running.port(), request.as_bytes()).await;
    assert_eq!(chunked.status, 413);
}

/// The clock is paused, so it jumps ahead whenever everything waits.
#[tokio::test(start_paused = true)]
async fn slow_requests_are_given_up_on() {
    let running = start().await;
    let half_a_head = "POST /mcp HTTP/1.1\r\nHost: 127".to_owned();
    let half_a_body = running.head(
        "POST",
        "Content-Type: application/json\r\nContent-Length: 9\r\n\r\n{",
    );
    for (request, limit) in [(half_a_head, 30), (half_a_body, 15)] {
        let mut stream = TcpStream::connect(("127.0.0.1", running.port()))
            .await
            .unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let began = tokio::time::Instant::now();
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).await.unwrap();
        assert!(began.elapsed() < Duration::from_secs(limit + 2));
        let answer = String::from_utf8(answer).unwrap();
        assert!(
            answer.is_empty() || answer.starts_with("HTTP/1.1 408"),
            "{answer}"
        );
    }
}

#[tokio::test]
async fn connections_past_the_limit_wait_their_turn() {
    let running = start().await;
    let mut held = Vec::new();
    for _ in 0..32 {
        held.push(
            TcpStream::connect(("127.0.0.1", running.port()))
                .await
                .unwrap(),
        );
    }
    let mut next = TcpStream::connect(("127.0.0.1", running.port()))
        .await
        .unwrap();
    next.write_all(running.head("GET", "\r\n").as_bytes())
        .await
        .unwrap();
    let mut byte = [0u8; 1];
    let early = tokio::time::timeout(Duration::from_millis(300), next.read(&mut byte)).await;
    assert!(early.is_err(), "served past the limit");
    held.pop();
    let read = tokio::time::timeout(Duration::from_secs(10), next.read(&mut byte)).await;
    assert_eq!(read.unwrap().unwrap(), 1);
}

#[tokio::test]
async fn stopping_frees_the_port_and_ends_what_runs() {
    let running = start().await;
    let port = running.port();
    let session = running.session().await;
    let mut call = running
        .start_call(&session, 1, "browser_get_text", json!({}))
        .await;
    let idle = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    // Half a request head, and nothing after it.
    let mut stuck = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    stuck.write_all(b"POST /mcp HT").await.unwrap();
    let browser = running.browser.clone();
    until("the call runs", || browser.running.load(SeqCst) == 1).await;

    let began = std::time::Instant::now();
    running.server.stop().await;
    assert!(began.elapsed() < Duration::from_secs(4));
    assert_eq!(browser.running.load(SeqCst), 0);
    assert_eq!(browser.cancelled.load(SeqCst), 1);
    // The agent is told rather than cut off.
    assert_eq!(read_response(&mut call).await.json()["id"], 1);

    let again = start_on(port).await;
    assert_eq!(again.port(), port);
    assert_eq!(again.initialize_as("again", "2025-11-25").await.status, 200);
    drop((idle, stuck));
}

#[tokio::test]
async fn dropping_the_server_stops_it_too() {
    let running = start().await;
    let port = running.port();
    drop(running.server);
    for _ in 0..50 {
        let result = Server::start(port, manual(&Token::generate().unwrap()), fake()).await;
        if result.is_ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the port was never freed");
}
