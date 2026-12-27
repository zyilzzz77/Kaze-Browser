//! Signing in to Google the way a desktop app does: the person allows it in
//! their own browser, and the answer comes back to a port of this computer
//! that is open for that one answer.

use std::future::Future;
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use reqwest::StatusCode;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use url::Url;
use zeroize::Zeroizing;

use crate::http::SMALL;
use crate::{CloudError, Http};

/// Files this app made, and who it is that signed in. Nothing else.
pub const SCOPES: &str = "https://www.googleapis.com/auth/drive.file openid email profile";
const DRIVE_FILE: &str = "https://www.googleapis.com/auth/drive.file";
/// How long the port waits for the person.
pub const SIGN_IN_FOR: Duration = Duration::from_secs(180);
/// A key is renewed this long before it ends.
const EARLY: i64 = 120;
const MAX_REQUEST: usize = 16 * 1024;
const MAX_PENDING_SOCKETS: usize = 16;

pub struct Credentials {
    pub id: String,
    pub secret: Zeroizing<String>,
}

/// Proof that whoever turns the code into a key is who asked for the code.
pub struct Pkce {
    verifier: Zeroizing<String>,
    state: String,
}

fn random() -> Result<String, CloudError> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    SystemRandom::new()
        .fill(bytes.as_mut_slice())
        .map_err(|_| CloudError::Local)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes.as_slice()))
}

impl Pkce {
    pub fn new() -> Result<Self, CloudError> {
        Ok(Self {
            verifier: Zeroizing::new(random()?),
            state: random()?,
        })
    }

    pub(crate) fn challenge(&self) -> String {
        URL_SAFE_NO_PAD.encode(Sha256::digest(self.verifier.as_bytes()))
    }

    #[cfg(test)]
    pub(crate) fn parts(&self) -> (&str, &str) {
        (&self.verifier, &self.state)
    }

    /// The page on which the person allows it.
    pub fn page(&self, http: &Http, credentials: &Credentials, redirect: &str) -> Url {
        let mut page = http.endpoints.authorize.clone();
        page.query_pairs_mut()
            .append_pair("client_id", &credentials.id)
            .append_pair("redirect_uri", redirect)
            .append_pair("response_type", "code")
            .append_pair("scope", SCOPES)
            .append_pair("code_challenge", &self.challenge())
            .append_pair("code_challenge_method", "S256")
            .append_pair("state", &self.state)
            .append_pair("access_type", "offline")
            // Else a second sign-in brings no key that lasts.
            .append_pair("prompt", "consent select_account");
        page
    }
}

/// The port the answer comes back to.
pub struct Loopback {
    listener: TcpListener,
    port: u16,
}

const DONE: &str = "<!doctype html><html lang=\"id\"><meta charset=\"utf-8\"><meta name=\"color-scheme\" content=\"light dark\"><title>Zephium Cloud By Lydev</title><style>body{font:16px/1.6 system-ui,sans-serif;display:grid;place-content:center;min-height:90vh;margin:0;padding:24px;text-align:center}h1{font-size:22px;font-weight:600;margin:0 0 6px}p{margin:0;opacity:.7}</style><h1>Terhubung ke Zephium Cloud By Lydev</h1><p>Menyiapkan akun di Zephium… Tab ini bisa ditutup.</p></html>";
const NOT_DONE: &str = "<!doctype html><html lang=\"id\"><meta charset=\"utf-8\"><meta name=\"color-scheme\" content=\"light dark\"><title>Zephium Cloud By Lydev</title><style>body{font:16px/1.6 system-ui,sans-serif;display:grid;place-content:center;min-height:90vh;margin:0;padding:24px;text-align:center}h1{font-size:22px;font-weight:600;margin:0 0 6px}p{margin:0;opacity:.7}</style><h1>Belum terhubung</h1><p>Izin tidak diberikan. Tab ini bisa ditutup.</p></html>";

enum Heard {
    Code(Zeroizing<String>),
    Refused,
    /// Not the answer waited for: another page, or another's state.
    Other,
}

impl Loopback {
    pub async fn open() -> Result<Self, CloudError> {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|_| CloudError::Local)?;
        let port = listener.local_addr().map_err(|_| CloudError::Local)?.port();
        Ok(Self { listener, port })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn address(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Waits for the code that answers `pkce`. Any page on this computer may
    /// knock here, and browsers often open an idle preconnect socket ahead of
    /// the redirect, so connections are read concurrently without letting a
    /// silent socket stall the real answer.
    pub async fn code(
        self,
        pkce: &Pkce,
        within: Duration,
        cancelled: impl Future<Output = ()>,
    ) -> Result<Zeroizing<String>, CloudError> {
        tokio::pin!(cancelled);
        let listen = async {
            let mut tasks = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = self.listener.accept(), if tasks.len() < MAX_PENDING_SOCKETS => {
                        let Ok((stream, _)) = accepted else {
                            return Err(CloudError::Local);
                        };
                        let port = self.port;
                        let state = pkce.state.clone();
                        tasks.spawn(async move {
                            tokio::time::timeout(
                                Duration::from_secs(5),
                                hear_socket(stream, port, &state),
                            )
                            .await
                            .unwrap_or(Ok(Heard::Other))
                        });
                    }
                    Some(joined) = tasks.join_next(), if !tasks.is_empty() => {
                        match joined {
                            Ok(Ok(Heard::Code(code))) => return Ok(code),
                            Ok(Ok(Heard::Refused)) => return Err(CloudError::Denied),
                            _ => {}
                        }
                    }
                }
            }
        };
        tokio::select! {
            biased;
            () = &mut cancelled => Err(CloudError::Cancelled),
            heard = tokio::time::timeout(within, listen) => {
                heard.unwrap_or(Err(CloudError::TimedOut))
            }
        }
    }
}

async fn hear_socket(mut stream: TcpStream, port: u16, state: &str) -> std::io::Result<Heard> {
    let mut request = Zeroizing::new(Vec::with_capacity(2048));
    let mut part = Zeroizing::new([0u8; 2048]);
    while !request.windows(4).any(|end| end == b"\r\n\r\n") {
        let read = stream.read(part.as_mut_slice()).await?;
        if read == 0 || request.len() + read > MAX_REQUEST {
            return Ok(Heard::Other);
        }
        request.extend_from_slice(&part[..read]);
    }
    let heard = read_request(&request, port, state);
    let (status, page) = match &heard {
        Heard::Code(_) => ("200 OK", DONE),
        Heard::Refused => ("200 OK", NOT_DONE),
        Heard::Other => ("404 Not Found", ""),
    };
    let answer = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{page}",
        page.len()
    );
    stream.write_all(answer.as_bytes()).await?;
    stream.shutdown().await?;
    Ok(heard)
}

fn read_request(request: &[u8], port: u16, state: &str) -> Heard {
    let Ok(text) = std::str::from_utf8(request) else {
        return Heard::Other;
    };
    let mut lines = text.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (Some("GET"), Some(target)) = (first.next(), first.next()) else {
        return Heard::Other;
    };
    // A name that leads here is a page playing tricks with DNS.
    let host = format!("127.0.0.1:{port}");
    let named = lines
        .filter_map(|line| line.split_once(':'))
        .any(|(name, value)| name.eq_ignore_ascii_case("host") && value.trim() == host);
    let Some(address) = named
        .then(|| Url::parse(&format!("http://{host}{target}")).ok())
        .flatten()
        .filter(|address| address.path() == "/")
    else {
        return Heard::Other;
    };
    let value = |name: &str| {
        address
            .query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| Zeroizing::new(value.into_owned()))
    };
    if value("state").is_none_or(|given| given.as_str() != state) {
        return Heard::Other;
    }
    match value("code").filter(|code| !code.is_empty()) {
        Some(code) => Heard::Code(code),
        None => Heard::Refused,
    }
}

/// The keys to the person's backups. Kept only as this computer sealed them.
#[derive(Clone, Serialize, Deserialize)]
pub struct Tokens {
    pub access: Zeroizing<String>,
    pub refresh: Zeroizing<String>,
    /// Unix seconds.
    pub until: i64,
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tokens([REDACTED])")
    }
}

impl Tokens {
    pub fn fresh(&self, now: i64) -> bool {
        now < self.until - EARLY
    }
}

/// Who signed in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    #[serde(rename = "sub")]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub email: String,
}

#[derive(Deserialize)]
struct Granted {
    access_token: Zeroizing<String>,
    #[serde(default)]
    refresh_token: Option<Zeroizing<String>>,
    #[serde(default)]
    expires_in: i64,
    #[serde(default)]
    scope: Option<String>,
}

#[derive(Deserialize)]
struct Refusal {
    error: String,
}

async fn granted(http: &Http, form: &[(&str, &str)]) -> Result<Granted, CloudError> {
    let body = Zeroizing::new(
        url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(form)
            .finish(),
    );
    let request = http
        .client
        .post(http.endpoints.token.clone())
        .header("content-type", "application/x-www-form-urlencoded")
        .body(body.as_bytes().to_vec());
    let (status, _, body) = http.send(request, SMALL).await?;
    if status.is_success() {
        return serde_json::from_slice(&body).map_err(|_| CloudError::Malformed);
    }
    if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS {
        return Err(CloudError::Busy);
    }
    match serde_json::from_slice::<Refusal>(&body) {
        Ok(refusal) if refusal.error == "invalid_grant" => Err(CloudError::SignedOut),
        Ok(refusal) if refusal.error == "invalid_client" => Err(CloudError::NoClient),
        _ => Err(CloudError::Refused),
    }
}

/// Turns the code into keys.
pub async fn exchange(
    http: &Http,
    credentials: &Credentials,
    pkce: &Pkce,
    code: &str,
    redirect: &str,
    now: i64,
) -> Result<Tokens, CloudError> {
    let granted = granted(
        http,
        &[
            ("client_id", &credentials.id),
            ("client_secret", &credentials.secret),
            ("code", code),
            ("code_verifier", &pkce.verifier),
            ("grant_type", "authorization_code"),
            ("redirect_uri", redirect),
        ],
    )
    .await?;
    // Google lets the person untick what is asked for, so the granted scope
    // must explicitly confirm `drive.file`.
    if !granted
        .scope
        .as_deref()
        .is_some_and(|scope| scope.split_whitespace().any(|part| part == DRIVE_FILE))
    {
        return Err(CloudError::MissingPermission);
    }
    Ok(Tokens {
        access: granted.access_token,
        refresh: granted.refresh_token.ok_or(CloudError::Malformed)?,
        until: now.saturating_add(granted.expires_in),
    })
}

/// A new key for the hour to come.
pub async fn refresh(
    http: &Http,
    credentials: &Credentials,
    tokens: &Tokens,
    now: i64,
) -> Result<Tokens, CloudError> {
    let granted = granted(
        http,
        &[
            ("client_id", &credentials.id),
            ("client_secret", &credentials.secret),
            ("refresh_token", &tokens.refresh),
            ("grant_type", "refresh_token"),
        ],
    )
    .await?;
    Ok(Tokens {
        access: granted.access_token,
        refresh: granted
            .refresh_token
            .unwrap_or_else(|| tokens.refresh.clone()),
        until: now.saturating_add(granted.expires_in),
    })
}

/// Tells Google that the keys are not to be taken any more.
pub async fn revoke(http: &Http, tokens: &Tokens) -> Result<(), CloudError> {
    let body = Zeroizing::new(
        url::form_urlencoded::Serializer::new(String::new())
            .append_pair("token", &tokens.refresh)
            .finish(),
    );
    let request = http
        .client
        .post(http.endpoints.revoke.clone())
        .header("content-type", "application/x-www-form-urlencoded")
        .body(body.as_bytes().to_vec());
    let (status, _, _) = http.send(request, SMALL).await?;
    // Keys that are no longer good are as gone as they can be.
    if status.is_success() || status == StatusCode::BAD_REQUEST {
        Ok(())
    } else {
        Err(CloudError::Refused)
    }
}

pub async fn profile(http: &Http, tokens: &Tokens) -> Result<Account, CloudError> {
    let request = http
        .client
        .get(http.endpoints.userinfo.clone())
        .bearer_auth(tokens.access.as_str());
    let (status, _, body) = http.send(request, SMALL).await?;
    match status {
        StatusCode::UNAUTHORIZED => Err(CloudError::SignedOut),
        status if status.is_success() => {
            let mut account: Account =
                serde_json::from_slice(&body).map_err(|_| CloudError::Malformed)?;
            if account.id.is_empty() || account.id.len() > 255 {
                return Err(CloudError::Malformed);
            }
            for text in [&mut account.name, &mut account.email] {
                *text = text.chars().filter(|c| !c.is_control()).take(320).collect();
            }
            Ok(account)
        }
        status if status.is_server_error() => Err(CloudError::Busy),
        _ => Err(CloudError::Refused),
    }
}
