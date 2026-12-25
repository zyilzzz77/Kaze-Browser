//! Apps that sign in by address, and what must never get them in.
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::{json, Value};
use url::form_urlencoded::Serializer;
use zephium_browser_mcp::{
    Answer, BrowserTools, Caller, Grant, PairingEnd, PairingStep, Server, Token, ToolCall,
    ToolFuture, ToolOutput,
};

use crate::support::{exchange, Door, Response};

const HOME: &str = "http://localhost:51004/callback";
const VERIFIER: &str = "a-verifier-of-at-least-forty-three-characters-0";

#[derive(Clone, Copy, PartialEq)]
enum Keeping {
    Works,
    Fails,
    Hangs,
}

/// A browser that keeps grants as the desktop does.
struct Keeper {
    server: OnceLock<Weak<Server>>,
    grants: Mutex<Vec<Grant>>,
    keeping: Mutex<Keeping>,
}

impl BrowserTools for Keeper {
    fn js_allowed(&self) -> bool {
        false
    }

    fn call(&self, _: Caller, _: ToolCall) -> ToolFuture {
        Box::pin(async {
            Ok(Answer {
                output: ToolOutput::Text("done".into()),
                site: None,
            })
        })
    }

    fn activity(&self) {}

    fn keep(
        &self,
        grant: Grant,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send>> {
        let keeping = *self.keeping.lock().unwrap();
        if keeping == Keeping::Works {
            let mut grants = self.grants.lock().unwrap();
            grants.push(grant);
            let server = self.server.get().and_then(Weak::upgrade).unwrap();
            server.allow(grants.clone());
        }
        Box::pin(async move {
            if keeping == Keeping::Hangs {
                std::future::pending::<()>().await;
            }
            keeping == Keeping::Works
        })
    }
}

pub struct Desk {
    pub server: Arc<Server>,
    browser: Arc<Keeper>,
}

impl Desk {
    pub async fn start() -> Self {
        let browser = Arc::new(Keeper {
            server: OnceLock::new(),
            grants: Mutex::default(),
            keeping: Mutex::new(Keeping::Works),
        });
        let server = Server::start(0, Vec::new(), browser.clone()).await.unwrap();
        let server = Arc::new(server);
        assert!(browser.server.set(Arc::downgrade(&server)).is_ok());
        Self { server, browser }
    }

    pub fn port(&self) -> u16 {
        self.server.port()
    }

    fn step(&self) -> Option<PairingStep> {
        self.server.pairing().map(|pairing| pairing.step)
    }

    fn code(&self) -> String {
        match self.step() {
            Some(PairingStep::Asking { code, .. }) => code,
            other => panic!("{other:?}"),
        }
    }

    fn tries_left(&self) -> u8 {
        match self.step() {
            Some(PairingStep::Asking { tries_left, .. }) => tries_left,
            other => panic!("{other:?}"),
        }
    }

    async fn get(&self, path: &str, lines: &str) -> Response {
        let port = self.port();
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n{lines}\r\n"
        );
        exchange(port, request.as_bytes()).await
    }

    async fn post(&self, path: &str, lines: &str, body: &str) -> Response {
        let port = self.port();
        let request = format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n{lines}Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        exchange(port, request.as_bytes()).await
    }

    async fn register(&self, claims: Value) -> Response {
        self.post(
            "/register",
            "Content-Type: application/json\r\n",
            &claims.to_string(),
        )
        .await
    }

    async fn client_id(&self) -> String {
        let claims = json!({"client_name": "Codex", "redirect_uris": [HOME]});
        let registered = self.register(claims).await;
        assert_eq!(registered.status, 201);
        registered.json()["client_id"].as_str().unwrap().to_owned()
    }

    async fn page(&self, query: &str) -> Response {
        self.get(&format!("/authorize?{query}"), "").await
    }

    /// Types a code on the page, as a browser sends it.
    async fn guess(&self, flow: &str, code: &str) -> Response {
        let lines = format!(
            "Content-Type: application/x-www-form-urlencoded\r\nOrigin: http://127.0.0.1:{}\r\nSec-Fetch-Site: same-origin\r\n",
            self.port()
        );
        let body = form(&[("flow", flow), ("code", code)]);
        self.post("/authorize", &lines, &body).await
    }

    /// Opens the page, types the right code, and returns where it leads.
    pub async fn sign_in(&self, query: &str) -> String {
        let page = self.page(query).await;
        assert_eq!(page.status, 200, "{}", page.body);
        let back = self.guess(&flow_of(&page), &self.code()).await;
        assert_eq!(back.status, 303, "{}", back.body);
        back.header("location").unwrap().to_owned()
    }

    async fn redeem(&self, pairs: &[(&str, &str)]) -> Response {
        self.post(
            "/token",
            "Content-Type: application/x-www-form-urlencoded\r\n",
            &form(pairs),
        )
        .await
    }

    /// Everything up to the authorization code.
    async fn code_for(&self, client_id: &str) -> String {
        assert!(self.server.open_pairing());
        let back = self.sign_in(&form(&wants(client_id))).await;
        let back = url::Url::parse(&back).unwrap();
        let code = back.query_pairs().find(|(name, _)| name == "code");
        code.unwrap().1.into_owned()
    }
}

fn form(pairs: &[(&str, &str)]) -> String {
    Serializer::new(String::new()).extend_pairs(pairs).finish()
}

fn challenge() -> &'static str {
    static CHALLENGE: OnceLock<String> = OnceLock::new();
    CHALLENGE.get_or_init(|| {
        let hash = ring::digest::digest(&ring::digest::SHA256, VERIFIER.as_bytes());
        URL_SAFE_NO_PAD.encode(hash)
    })
}

/// What an app asks for on the sign-in page.
fn wants(client_id: &str) -> Vec<(&str, &str)> {
    vec![
        ("response_type", "code"),
        ("client_id", client_id),
        ("redirect_uri", HOME),
        ("code_challenge", challenge()),
        ("code_challenge_method", "S256"),
        ("state", "from the app"),
    ]
}

fn with<'a>(
    mut pairs: Vec<(&'a str, &'a str)>,
    name: &'a str,
    value: Option<&'a str>,
) -> Vec<(&'a str, &'a str)> {
    pairs.retain(|(known, _)| *known != name);
    pairs.extend(value.map(|value| (name, value)));
    pairs
}

fn redeeming<'a>(client_id: &'a str, code: &'a str) -> Vec<(&'a str, &'a str)> {
    vec![
        ("grant_type", "authorization_code"),
        ("client_id", client_id),
        ("redirect_uri", HOME),
        ("code_verifier", VERIFIER),
        ("code", code),
    ]
}

fn flow_of(page: &Response) -> String {
    let (_, rest) = page.body.split_once("name=\"flow\" value=\"").unwrap();
    rest.split_once('"').unwrap().0.to_owned()
}

fn wrong(code: &str) -> String {
    let number: u32 = code.parse().unwrap();
    format!("{:06}", (number + 1) % 1_000_000)
}

const fn ended(end: PairingEnd) -> Option<PairingStep> {
    Some(PairingStep::Ended(end))
}

#[tokio::test]
async fn an_app_finds_its_way_and_gets_a_token_of_its_own() {
    let desk = Desk::start().await;
    let port = desk.port();
    for path in [
        "/.well-known/oauth-protected-resource",
        "/.well-known/oauth-protected-resource/mcp",
    ] {
        let resource = desk.get(path, "").await.json();
        assert_eq!(resource["resource"], format!("http://127.0.0.1:{port}/mcp"));
        assert_eq!(
            resource["authorization_servers"],
            json!([format!("http://127.0.0.1:{port}")])
        );
    }
    // The name the app used is the name it is told.
    let request = format!("GET /.well-known/oauth-authorization-server HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n\r\n");
    let server = exchange(port, request.as_bytes()).await.json();
    assert_eq!(
        server,
        json!({
            "issuer": format!("http://localhost:{port}"),
            "authorization_endpoint": format!("http://localhost:{port}/authorize"),
            "token_endpoint": format!("http://localhost:{port}/token"),
            "registration_endpoint": format!("http://localhost:{port}/register"),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code"],
            "code_challenge_methods_supported": ["S256"],
            "token_endpoint_auth_methods_supported": ["none"],
            "authorization_response_iss_parameter_supported": true,
        })
    );

    let client_id = desk.client_id().await;
    assert!(desk.server.open_pairing());
    assert_eq!(desk.step(), Some(PairingStep::Waiting));
    let back = desk.sign_in(&form(&wants(&client_id))).await;
    let back = url::Url::parse(&back).unwrap();
    assert!(back.as_str().starts_with(HOME));
    let said: std::collections::HashMap<_, _> = back.query_pairs().collect();
    assert_eq!(said["state"], "from the app");
    assert_eq!(said["iss"], format!("http://127.0.0.1:{port}"));
    // The notice with the code is gone, and the app is on its way.
    assert_eq!(desk.step(), Some(PairingStep::Waiting));

    let answer = desk.redeem(&redeeming(&client_id, &said["code"])).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(answer.header("cache-control"), Some("no-store"));
    let answer = answer.json();
    assert_eq!(answer["token_type"], "Bearer");
    assert_eq!(answer.as_object().unwrap().len(), 2);
    assert_eq!(desk.step(), ended(PairingEnd::Connected));
    let kept = desk.browser.grants.lock().unwrap().clone();
    assert_eq!(kept[0].name.as_deref(), Some("Codex"));
    assert_eq!(kept[0].id.len(), "web-".len() + 12);

    let token = Token::parse(answer["access_token"].as_str().unwrap()).unwrap();
    let door = Door::new(port, token);
    let opened = door.initialize_as("something else", "2025-11-25").await;
    assert_eq!(opened.status, 200);
    let client = &desk.server.clients()[0];
    assert_eq!(client.app, kept[0].id);
    assert_eq!(client.client, "Codex");
    desk.server.close_pairing();
    assert_eq!(desk.step(), None);
}

#[tokio::test]
async fn the_page_is_locked_down_and_never_holds_the_code() {
    let desk = Desk::start().await;
    let name = "<script>alert(1)</script>\"'&";
    let claims = json!({"client_name": name, "redirect_uris": [HOME]});
    let client_id = desk.register(claims).await.json();
    let client_id = client_id["client_id"].as_str().unwrap();
    desk.server.open_pairing();
    let page = desk.page(&form(&wants(client_id))).await;
    let code = desk.code();
    let missed = desk.guess(&flow_of(&page), &wrong(&code)).await;
    assert!(missed.body.contains("4 tries left"));
    for page in [&page, &missed] {
        assert_eq!(page.status, 200);
        let policy = page.header("content-security-policy").unwrap();
        let (_, style) = page.body.split_once("<style>").unwrap();
        let style = style.split_once("</style>").unwrap().0;
        let hash = ring::digest::digest(&ring::digest::SHA256, style.as_bytes());
        let hash = base64::engine::general_purpose::STANDARD.encode(hash);
        assert_eq!(
            policy,
            format!("default-src 'none'; style-src 'sha256-{hash}'; form-action 'self' http://localhost:51004; base-uri 'none'; frame-ancestors 'none'")
        );
        for (name, value) in [
            ("x-frame-options", "DENY"),
            ("referrer-policy", "same-origin"),
            ("cross-origin-opener-policy", "same-origin"),
            ("cache-control", "no-store"),
            ("x-content-type-options", "nosniff"),
            ("content-type", "text/html; charset=utf-8"),
        ] {
            assert_eq!(page.header(name), Some(value));
        }
        assert!(page.header("set-cookie").is_none());
        assert!(!page.body.contains("<script"));
        assert!(page.body.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(page.body.contains("localhost:51004"));
        assert!(!page.body.contains(&code) && !page.head.contains(&code));
        assert_eq!(flow_of(page).len(), 43);
    }
}

#[tokio::test]
async fn no_code_without_a_pressed_connect() {
    let desk = Desk::start().await;
    let client_id = desk.client_id().await;
    let query = form(&wants(&client_id));
    let page = desk.page(&query).await;
    assert!(page
        .body
        .contains("choose Connect by address, then reload this page"));
    assert!(!page.body.contains("<form"));
    assert_eq!(desk.step(), None);
    assert_eq!(desk.guess("", "").await.status, 403);
    assert_eq!(desk.guess("", "000000").await.status, 403);
    // A code that was never given out buys nothing.
    for code in ["", "x"] {
        let refused = desk.redeem(&redeeming(&client_id, code)).await;
        assert_eq!(refused.json()["error"], "invalid_grant");
    }
    // The reload the page asks for.
    desk.server.open_pairing();
    assert_eq!(desk.page(&query).await.status, 200);
    desk.code();
    // Cancelled in Zephium, the page is worth nothing.
    let page = desk.page(&query).await;
    let code = desk.code();
    desk.server.close_pairing();
    assert_eq!(desk.guess(&flow_of(&page), &code).await.status, 403);
    assert!(desk.browser.grants.lock().unwrap().is_empty());
}

#[tokio::test]
async fn cross_site_get_image_and_iframe_open_no_flow() {
    let desk = Desk::start().await;
    let client_id = desk.client_id().await;
    let path = format!("/authorize?{}", form(&wants(&client_id)));
    desk.server.open_pairing();
    let sent = |site: &str, mode: &str, dest: &str| {
        format!("Sec-Fetch-Site: {site}\r\nSec-Fetch-Mode: {mode}\r\nSec-Fetch-Dest: {dest}\r\n")
    };
    for lines in [
        sent("cross-site", "navigate", "document"),
        sent("same-site", "navigate", "document"),
        sent("same-origin", "navigate", "document"),
        sent("cross-site", "no-cors", "image"),
        sent("none", "no-cors", "image"),
        sent("none", "navigate", "iframe"),
        sent("cross-site", "navigate", "iframe"),
        "Sec-Fetch-Site: cross-site\r\n".into(),
        "Sec-Fetch-Site: none\r\nSec-Fetch-Site: none\r\n".into(),
        "Origin: null\r\n".into(),
        format!("Origin: http://127.0.0.1:{}\r\n", desk.port()),
    ] {
        let refused = desk.get(&path, &lines).await;
        assert_eq!(refused.status, 403, "{lines}");
        assert!(!refused.body.contains("<form"));
        assert_eq!(desk.step(), Some(PairingStep::Waiting), "{lines}");
    }
    let opened = desk.get(&path, &sent("none", "navigate", "document")).await;
    assert_eq!(opened.status, 200);
}

#[tokio::test]
async fn null_and_foreign_origin_posts_are_refused() {
    let desk = Desk::start().await;
    let port = desk.port();
    let client_id = desk.client_id().await;
    desk.server.open_pairing();
    let page = desk.page(&form(&wants(&client_id))).await;
    let body = form(&[("flow", &flow_of(&page)), ("code", &desk.code())]);
    let kind = "Content-Type: application/x-www-form-urlencoded\r\n";
    let own = format!("Origin: http://127.0.0.1:{port}\r\n");
    for lines in [
        kind.to_owned(),
        format!("{kind}Origin: null\r\n"),
        format!("{kind}Origin: https://evil.example\r\n"),
        format!("{kind}Origin: https://127.0.0.1:{port}\r\n"),
        format!("{kind}Origin: http://127.0.0.1\r\n"),
        // Ours, but not the name this request went to.
        format!("{kind}Origin: http://localhost:{port}\r\n"),
        format!("{kind}{own}{own}"),
        format!("{kind}{own}Sec-Fetch-Site: cross-site\r\n"),
        format!("{kind}{own}Sec-Fetch-Site: none\r\n"),
        format!("Content-Type: text/plain\r\n{own}"),
        own.clone(),
    ] {
        let refused = desk.post("/authorize", &lines, &body).await;
        assert_eq!(refused.status, 403, "{lines}");
        assert_eq!(desk.tries_left(), 5, "{lines}");
    }
    let long = format!("{body}&x={}", "x".repeat(4096));
    let lines = format!("{kind}{own}");
    assert_eq!(desk.post("/authorize", &lines, &long).await.status, 413);
    let twice = format!("{body}&code=000000");
    assert_eq!(desk.post("/authorize", &lines, &twice).await.status, 400);
    assert_eq!(desk.tries_left(), 5);
    assert_eq!(desk.post("/authorize", &lines, &body).await.status, 303);
}

#[tokio::test]
async fn two_flows_cancel_each_other() {
    let desk = Desk::start().await;
    let client_id = desk.client_id().await;
    desk.server.open_pairing();
    let first = desk.page(&form(&wants(&client_id))).await;
    let code = desk.code();
    let other = with(wants(&client_id), "state", Some("another"));
    let second = desk.page(&form(&other)).await;
    assert_eq!(second.status, 403);
    assert!(second.body.contains("Two apps"));
    assert_eq!(desk.step(), ended(PairingEnd::TwoApps));
    let refused = desk.guess(&flow_of(&first), &code).await;
    assert!(refused.body.contains("Two apps"));
    // A new press starts over, with a new code and a new page.
    desk.server.open_pairing();
    let again = desk.page(&form(&other)).await;
    assert_ne!(flow_of(&again), flow_of(&first));
    assert_eq!(desk.guess(&flow_of(&first), &desk.code()).await.status, 403);
    assert_eq!(desk.tries_left(), 5);
}

#[tokio::test]
async fn a_reload_is_the_same_flow() {
    let desk = Desk::start().await;
    let client_id = desk.client_id().await;
    desk.server.open_pairing();
    let query = form(&wants(&client_id));
    let first = desk.page(&query).await;
    let code = desk.code();
    desk.guess(&flow_of(&first), &wrong(&code)).await;
    let again = desk.page(&query).await;
    assert_eq!(flow_of(&again), flow_of(&first));
    assert_eq!(desk.code(), code);
    assert_eq!(desk.tries_left(), 4, "a reload gives no tries back");
    let spaced = format!(" {} {}", &code[..3], &code[3..]);
    assert_eq!(desk.guess(&flow_of(&again), &spaced).await.status, 303);
}

#[tokio::test(flavor = "multi_thread")]
async fn fifty_parallel_guesses_count_as_five() {
    let desk = Arc::new(Desk::start().await);
    let client_id = desk.client_id().await;
    desk.server.open_pairing();
    let page = desk.page(&form(&wants(&client_id))).await;
    let (flow, code) = (flow_of(&page), desk.code());
    let missed = wrong(&code);
    let guesses: Vec<_> = (0..50)
        .map(|_| {
            let (desk, flow, missed) = (desk.clone(), flow.clone(), missed.clone());
            tokio::spawn(async move { desk.guess(&flow, &missed).await })
        })
        .collect();
    let mut asked_again = 0;
    for guess in guesses {
        let answer = guess.await.unwrap();
        asked_again += usize::from(answer.status == 200);
        assert_ne!(answer.status, 303);
    }
    // Four were asked to try again, the fifth ended it for all the others.
    assert_eq!(asked_again, 4);
    assert_eq!(desk.step(), ended(PairingEnd::TooManyTries));
    assert_eq!(desk.guess(&flow, &code).await.status, 403);
}

#[tokio::test]
async fn a_code_is_used_once_with_a_right_or_wrong_verifier() {
    let desk = Desk::start().await;
    let client_id = desk.client_id().await;
    let another = {
        let claims = json!({"client_name": "Other", "redirect_uris": [HOME]});
        let registered = desk.register(claims).await.json();
        registered["client_id"].as_str().unwrap().to_owned()
    };
    let resource = format!("http://127.0.0.1:{}/other", desk.port());
    for (name, value) in [
        ("code_verifier", Some("x".repeat(43))),
        ("code_verifier", None),
        ("client_id", Some(another)),
        (
            "redirect_uri",
            Some("http://localhost:51005/callback".into()),
        ),
        ("grant_type", Some("refresh_token".into())),
        ("resource", Some(resource)),
    ] {
        let code = desk.code_for(&client_id).await;
        let good = redeeming(&client_id, &code);
        let bad = with(good.clone(), name, value.as_deref());
        let refused = desk.redeem(&bad).await;
        assert_eq!(refused.status, 400, "{name}");
        assert_eq!(refused.json()["error"], "invalid_grant", "{name}");
        assert_eq!(desk.step(), ended(PairingEnd::NotKept));
        assert_eq!(desk.redeem(&good).await.status, 400, "{name}");
    }
    assert!(desk.browser.grants.lock().unwrap().is_empty());

    let code = desk.code_for(&client_id).await;
    let good = redeeming(&client_id, &code);
    // A guess leaves the real one alone.
    assert_eq!(
        desk.redeem(&with(good.clone(), "code", Some("x")))
            .await
            .status,
        400
    );
    assert_eq!(desk.redeem(&good).await.status, 200);
    assert_eq!(desk.redeem(&good).await.status, 400);
    // Presenting it again ends nothing that works.
    assert_eq!(desk.browser.grants.lock().unwrap().len(), 1);
    assert_eq!(desk.step(), ended(PairingEnd::Connected));
}

#[tokio::test]
async fn a_grant_that_was_not_kept_gives_no_token() {
    let desk = Desk::start().await;
    let client_id = desk.client_id().await;
    for keeping in [Keeping::Fails, Keeping::Hangs] {
        *desk.browser.keeping.lock().unwrap() = keeping;
        let code = desk.code_for(&client_id).await;
        let began = std::time::Instant::now();
        let refused = desk.redeem(&redeeming(&client_id, &code)).await;
        assert!(began.elapsed() < Duration::from_secs(8));
        assert_eq!(refused.status, 500);
        assert!(refused.json().get("access_token").is_none());
        assert_eq!(desk.step(), ended(PairingEnd::NotKept));
    }
}

#[tokio::test]
async fn registering_keeps_only_addresses_on_this_computer() {
    let desk = Desk::start().await;
    let own = format!("http://localhost:{}/callback", desk.port());
    let registered = desk
        .register(json!({
            "client_name": " Zeph\u{202e}ium\u{200b}\n",
            "redirect_uris": ["https://claude.ai/callback", own, HOME, "app://x"],
            "token_endpoint_auth_method": "client_secret_post",
        }))
        .await;
    assert_eq!(registered.status, 201);
    let registered = registered.json();
    assert_eq!(registered["client_name"], "Zephium");
    assert_eq!(registered["redirect_uris"], json!([HOME]));
    assert_eq!(registered["token_endpoint_auth_method"], "none");
    assert!(registered.get("client_secret").is_none());
    for claims in [
        json!({"redirect_uris": []}),
        json!({"client_name": "x"}),
        json!({"redirect_uris": "http://localhost:1/"}),
        json!({"redirect_uris": [own]}),
        json!({"redirect_uris": ["http://user@localhost:51004/"]}),
    ] {
        let refused = desk.register(claims).await;
        assert_eq!(refused.status, 400);
        assert_eq!(refused.json()["error"], "invalid_redirect_uri");
    }
    let refused = desk.register(json!([])).await;
    assert_eq!(refused.json()["error"], "invalid_client_metadata");
    let long = desk.register(json!({"x": "x".repeat(20_000)})).await;
    assert_eq!(long.status, 413);
    assert_eq!(desk.step(), None);
}

#[tokio::test]
async fn a_request_that_breaks_a_rule_opens_no_flow() {
    let desk = Desk::start().await;
    let port = desk.port();
    let client_id = desk.client_id().await;
    desk.server.open_pairing();
    let good = wants(&client_id);
    let own = format!("http://localhost:{port}/callback");
    let not_ours = format!("http://127.0.0.1:{port}/");
    let forged = URL_SAFE_NO_PAD.encode(json!({"name": "x", "redirects": [own]}).to_string());
    let long = "x".repeat(1025);
    let odd = "!".repeat(43);
    for (name, value) in [
        ("response_type", Some("token")),
        ("response_type", None),
        ("client_id", Some("nobody")),
        ("client_id", Some(forged.as_str())),
        ("client_id", None),
        ("redirect_uri", None),
        ("redirect_uri", Some("https://evil.example/")),
        ("redirect_uri", Some("http://localhost:51004/other")),
        ("redirect_uri", Some("http://127.0.0.1:51004/callback")),
        ("redirect_uri", Some(own.as_str())),
        ("code_challenge", None),
        ("code_challenge", Some("short")),
        ("code_challenge", Some(odd.as_str())),
        ("code_challenge_method", Some("plain")),
        ("code_challenge_method", None),
        ("state", Some(long.as_str())),
        ("resource", Some(not_ours.as_str())),
        ("resource", Some("https://evil.example/mcp")),
    ] {
        let refused = desk.page(&form(&with(good.clone(), name, value))).await;
        assert_eq!(refused.status, 400, "{name} {value:?}");
        assert!(refused.header("location").is_none());
        assert_eq!(desk.step(), Some(PairingStep::Waiting));
    }
    let query = form(&good);
    for query in [
        format!("{query}&state=again"),
        format!("{query}&scope={}", "x".repeat(8 * 1024)),
        String::new(),
    ] {
        assert_eq!(desk.page(&query).await.status, 400);
    }
    assert_eq!(desk.step(), Some(PairingStep::Waiting));
    // An app picks a free port each time, and may name what it wants.
    let resource = format!("http://localhost:{port}/mcp");
    let moved = with(
        good,
        "redirect_uri",
        Some("http://localhost:60000/callback"),
    );
    let moved = with(moved, "resource", Some(&resource));
    assert_eq!(desk.page(&form(&moved)).await.status, 200);
    let Some(PairingStep::Asking {
        name, returns_to, ..
    }) = desk.step()
    else {
        panic!("it asks");
    };
    assert_eq!(
        (name.as_str(), returns_to.as_str()),
        ("Codex", "localhost:60000")
    );
}
