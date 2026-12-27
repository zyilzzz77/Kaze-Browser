use std::collections::BTreeMap;
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::google::Google;
use crate::{
    exchange, profile, refresh, revoke, CloudError, Credentials, Loopback, Pkce, Tokens, SCOPES,
};

fn credentials() -> Credentials {
    Credentials {
        id: "client".into(),
        secret: "not-a-secret".to_owned().into(),
    }
}

async fn knock(address: &str, target: &str, host: Option<&str>) -> String {
    let at = address.strip_prefix("http://").unwrap();
    let mut stream = tokio::net::TcpStream::connect(at).await.unwrap();
    let host = host.unwrap_or(at);
    stream
        .write_all(format!("GET {target} HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut answer = String::new();
    let _ = stream.read_to_string(&mut answer).await;
    answer
}

#[tokio::test]
async fn the_page_asks_for_no_more_than_it_needs_and_proves_who_asked() {
    let google = Google::start().await;
    let pkce = Pkce::new().unwrap();
    let page = pkce.page(&google.http, &credentials(), "http://127.0.0.1:9");
    let query: BTreeMap<_, _> = page.query_pairs().into_owned().collect();
    let (verifier, state) = pkce.parts();
    assert_eq!(
        query["code_challenge"],
        URL_SAFE_NO_PAD.encode(Sha256::digest(verifier))
    );
    assert_eq!(query["code_challenge_method"], "S256");
    assert_eq!(query["state"], state);
    assert_eq!(query["access_type"], "offline");
    assert_eq!(
        query["scope"],
        "https://www.googleapis.com/auth/drive.file openid email profile"
    );
    // The proof itself and the secret stay here.
    assert!(!page.as_str().contains(verifier) && !page.as_str().contains("not-a-secret"));
    assert_ne!(Pkce::new().unwrap().parts().1, state);
}

#[tokio::test]
async fn only_the_answer_that_was_waited_for_is_taken() {
    let pkce = Pkce::new().unwrap();
    let state = pkce.parts().1.to_owned();
    let port = Loopback::open().await.unwrap();
    let address = port.address();
    let person = tokio::spawn(async move {
        let right = format!("/?state={state}&code=4%2Fabc");
        for (target, host) in [
            ("/favicon.ico".to_owned(), None),
            ("/?state=another&code=stolen".to_owned(), None),
            ("/?code=stolen".to_owned(), None),
            (right.clone(), Some("rebound.example")),
        ] {
            let answer = knock(&address, &target, host).await;
            assert!(answer.starts_with("HTTP/1.1 404"), "{target}: {answer}");
        }
        knock(&address, &right, None).await
    });
    let code = port
        .code(&pkce, Duration::from_secs(10), std::future::pending())
        .await
        .unwrap();
    assert_eq!(code.as_str(), "4/abc");
    let page = person.await.unwrap();
    assert!(page.contains("Terhubung ke Zephium Cloud By Lydev"));
    assert!(page.contains("Tab ini bisa ditutup"));
}

#[tokio::test]
async fn a_refusal_a_cancel_and_no_answer_end_the_wait() {
    let pkce = Pkce::new().unwrap();
    let state = pkce.parts().1.to_owned();
    let port = Loopback::open().await.unwrap();
    let address = port.address();
    let person = tokio::spawn(async move {
        knock(
            &address,
            &format!("/?state={state}&error=access_denied"),
            None,
        )
        .await
    });
    let wait = Duration::from_secs(10);
    assert_eq!(
        port.code(&pkce, wait, std::future::pending())
            .await
            .unwrap_err(),
        CloudError::Denied
    );
    assert!(person.await.unwrap().contains("Belum terhubung"));

    let port = Loopback::open().await.unwrap();
    let address = port.address();
    assert_eq!(
        port.code(&pkce, wait, std::future::ready(()))
            .await
            .unwrap_err(),
        CloudError::Cancelled
    );
    // The port is closed with it.
    assert!(
        tokio::net::TcpStream::connect(address.strip_prefix("http://").unwrap())
            .await
            .is_err()
    );

    let port = Loopback::open().await.unwrap();
    assert_eq!(
        port.code(&pkce, Duration::from_millis(50), std::future::pending())
            .await
            .unwrap_err(),
        CloudError::TimedOut
    );
}

#[tokio::test]
async fn a_code_becomes_keys_that_are_renewed_and_taken_back() {
    let google = Google::start().await;
    let pkce = Pkce::new().unwrap();
    let tokens = exchange(
        &google.http,
        &credentials(),
        &pkce,
        "code",
        "http://127.0.0.1:9",
        1000,
    )
    .await
    .unwrap();
    assert!(tokens.fresh(1000 + 3400) && !tokens.fresh(1000 + 3500));
    assert_eq!(format!("{tokens:?}"), "Tokens([REDACTED])");
    let account = profile(&google.http, &tokens).await.unwrap();
    assert_eq!(
        (
            account.id.as_str(),
            account.name.as_str(),
            account.email.as_str()
        ),
        ("7", "Lily", "lily@example.com")
    );
    refresh(&google.http, &credentials(), &tokens, 9000)
        .await
        .unwrap();
    revoke(&google.http, &tokens).await.unwrap();
    let forms = std::mem::take(&mut google.state.lock().unwrap().forms);
    assert_eq!(forms[0]["code_verifier"], pkce.parts().0);
    assert_eq!(forms[0]["grant_type"], "authorization_code");
    assert_eq!(forms[1]["grant_type"], "refresh_token");
    assert_eq!(forms[1]["refresh_token"], "refresh");
    assert_eq!(forms[2]["token"], "refresh");
}

#[tokio::test]
async fn what_google_refuses_is_told_apart() {
    let google = Google::start().await;
    let tokens = Tokens {
        access: "a".to_owned().into(),
        refresh: "r".to_owned().into(),
        until: 0,
    };
    for (status, error, told) in [
        (400, "invalid_grant", CloudError::SignedOut),
        (401, "invalid_client", CloudError::NoClient),
        (503, "backend", CloudError::Busy),
        (400, "other", CloudError::Refused),
    ] {
        google
            .state
            .lock()
            .unwrap()
            .refuse
            .push((status, serde_json::json!({ "error": error })));
        assert_eq!(
            refresh(&google.http, &credentials(), &tokens, 0)
                .await
                .unwrap_err(),
            told
        );
    }
    // The person may untick Drive on Google's page, or omit scope entirely.
    for missing in ["openid email profile", ""] {
        google.state.lock().unwrap().scope = Some(missing.into());
        let pkce = Pkce::new().unwrap();
        assert_eq!(
            exchange(&google.http, &credentials(), &pkce, "code", "x", 0)
                .await
                .unwrap_err(),
            CloudError::MissingPermission
        );
    }
    google.state.lock().unwrap().refuse.push((
        200,
        serde_json::json!({
            "access_token": "access",
            "refresh_token": "refresh",
            "expires_in": 3600
        }),
    ));
    let pkce = Pkce::new().unwrap();
    assert_eq!(
        exchange(&google.http, &credentials(), &pkce, "code", "x", 0)
            .await
            .unwrap_err(),
        CloudError::MissingPermission
    );
    assert!(SCOPES.contains("drive.file") && !SCOPES.contains("auth/drive "));
}

#[tokio::test]
async fn idle_preconnect_sockets_never_delay_the_oauth_callback() {
    let pkce = Pkce::new().unwrap();
    let state = pkce.parts().1.to_owned();
    let port = Loopback::open().await.unwrap();
    let address = port.address();
    let at = address.strip_prefix("http://").unwrap().to_owned();

    // Three idle speculative TCP sockets open ahead of the redirect and send
    // nothing at all, just like Chromium's preconnect socket pool.
    let mut idle = Vec::new();
    for _ in 0..3 {
        idle.push(tokio::net::TcpStream::connect(&at).await.unwrap());
    }
    // Give the accept loop a moment to pick up the silent sockets first.
    tokio::time::sleep(Duration::from_millis(20)).await;

    let started = tokio::time::Instant::now();
    let addr = address.clone();
    let callback =
        tokio::spawn(
            async move { knock(&addr, &format!("/?state={state}&code=fast-ok"), None).await },
        );
    let code = port
        .code(&pkce, Duration::from_secs(10), std::future::pending())
        .await
        .unwrap();
    assert_eq!(code.as_str(), "fast-ok");
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "callback took {:?}, stalled by idle preconnect",
        started.elapsed()
    );
    let html = callback.await.unwrap();
    assert!(html.contains("Connection: close"));
    assert!(html.contains("Terhubung ke Zephium Cloud By Lydev"));
    drop(idle);
}
