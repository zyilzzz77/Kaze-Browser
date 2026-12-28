//! The official SDK's client, as real agents use it.
use std::sync::atomic::Ordering::SeqCst;
use std::sync::Arc;

use rmcp::model::{
    CallToolRequestParams, ClientCapabilities, ClientConfig, Implementation, ProtocolVersion,
};
use rmcp::service::{ClientLifecycleMode, ClientServiceExt, RunningService};
use rmcp::transport::auth::{AuthorizationRequest, OAuthState};
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::RoleClient;
use serde_json::{json, Value};
use zephium_browser_mcp::{PairingEnd, PairingStep};

use crate::bridge::Fixed;
use crate::signin::Desk;
use crate::support::{start, until, Running};

fn config() -> ClientConfig {
    ClientConfig::new(
        ClientCapabilities::default(),
        Implementation::new("official", "3.11"),
    )
}

/// The one that asks for the newest protocol first, and the plain one.
fn lifecycles() -> [ClientLifecycleMode; 2] {
    [
        ClientLifecycleMode::Auto {
            preferred_versions: vec![ProtocolVersion::LATEST],
            legacy_version: Some(ProtocolVersion::V_2025_11_25),
        },
        ClientLifecycleMode::Initialize,
    ]
}

async fn use_it(running: &Running, client: RunningService<RoleClient, ClientConfig>) {
    let info = client.peer_info().unwrap();
    assert_eq!(info.protocol_version, ProtocolVersion::V_2025_11_25);
    let tools = client.list_all_tools().await.unwrap();
    assert_eq!(tools.len(), 32);
    let text = tools.iter().find(|tool| tool.name == "browser_get_text");
    let meta = text.unwrap().meta.as_ref().unwrap();
    assert_eq!(
        meta.get("anthropic/maxResultSizeChars"),
        Some(&json!(120_000))
    );
    assert!(tools.iter().all(|tool| tool.annotations.is_some()));

    let call = |name: &'static str, args: Value| {
        let args = args.as_object().cloned().unwrap();
        CallToolRequestParams::new(name).with_arguments(args)
    };
    let tabs = client
        .call_tool(call("browser_list_tabs", json!({})))
        .await
        .unwrap();
    assert_ne!(tabs.is_error, Some(true));
    let picture = client
        .call_tool(call("browser_screenshot", json!({})))
        .await
        .unwrap();
    assert_eq!(picture.content.len(), 2);
    assert!(picture.structured_content.is_none());
    let failed = client
        .call_tool(call("browser_press_key", json!({"key": "Enter"})))
        .await
        .unwrap();
    assert_eq!(failed.is_error, Some(true));

    // Giving up on a call stops it in the browser.
    let browser = &running.browser;
    let stopped = browser.cancelled.load(SeqCst);
    let slow = client.call_tool(call("browser_get_text", json!({})));
    let gave_up = async {
        until("it runs", || browser.running.load(SeqCst) == 1).await;
    };
    // Dropping the future is how the SDK gives up on a call.
    tokio::select! {
        _ = slow => panic!("the gate is closed"),
        () = gave_up => {}
    }
    until("it is cancelled", || {
        browser.cancelled.load(SeqCst) == stopped + 1
    })
    .await;

    assert!(running
        .server
        .clients()
        .iter()
        .any(|client| client.client == "official"));
    client.cancel().await.unwrap();
    until("the session ends", || running.server.clients().is_empty()).await;
}

#[tokio::test]
async fn it_works_over_http() {
    let running = start().await;
    for lifecycle in lifecycles() {
        let url = format!("http://127.0.0.1:{}/mcp", running.port());
        let transport = StreamableHttpClientTransport::from_config(
            StreamableHttpClientTransportConfig::with_uri(url).auth_header(running.token.expose()),
        );
        let client = config()
            .serve_with_lifecycle(transport, lifecycle)
            .await
            .unwrap();
        use_it(&running, client).await;
    }
}

/// Codex, Cursor and others do the same when they are given an address only.
#[tokio::test]
async fn it_signs_in_by_address() {
    let desk = Desk::start().await;
    let url = format!("http://127.0.0.1:{}/mcp", desk.port());
    let mut signing_in = OAuthState::new(url.as_str(), None).await.unwrap();
    let request =
        AuthorizationRequest::new("http://localhost:51004/callback").with_client_name("Official");
    signing_in.start_authorization(request).await.unwrap();
    let page = signing_in.get_authorization_url().await.unwrap();
    let page = url::Url::parse(&page).unwrap();
    assert!(desk.server.open_pairing());
    let query = page.query().unwrap();
    let back = desk.sign_in(query).await;
    signing_in.handle_callback_url(&back).await.unwrap();
    assert_eq!(
        desk.server.pairing().unwrap().step,
        PairingStep::Ended(PairingEnd::Connected)
    );
    let manager = signing_in.into_authorization_manager().unwrap();
    let token = manager.get_access_token().await.unwrap();
    let transport = StreamableHttpClientTransport::from_config(
        StreamableHttpClientTransportConfig::with_uri(url).auth_header(token),
    );
    let client = config()
        .serve_with_lifecycle(transport, ClientLifecycleMode::Initialize)
        .await
        .unwrap();
    assert_eq!(client.list_all_tools().await.unwrap().len(), 32);
    let seen = &desk.server.clients()[0];
    assert_eq!(seen.client, "Official");
    assert!(seen.app.starts_with("web-"));
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn it_works_through_the_bridge() {
    let running = start().await;
    for lifecycle in lifecycles() {
        let (agent, ours) = tokio::io::duplex(64 * 1024);
        let (stdin, stdout) = tokio::io::split(ours);
        let source = Arc::new(Fixed::to(&running));
        let bridge = tokio::spawn(zephium_browser_mcp::bridge::run(source, stdin, stdout));
        let client = config()
            .serve_with_lifecycle(tokio::io::split(agent), lifecycle)
            .await
            .unwrap();
        use_it(&running, client).await;
        bridge.await.unwrap().unwrap();
    }
}
