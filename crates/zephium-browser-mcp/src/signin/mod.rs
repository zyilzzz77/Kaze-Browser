//! For apps that only know an address: the part of OAuth they need to get a
//! token of their own. Registering keeps nothing and lets nobody in. That
//! takes a window the person opened in Zephium and the code shown there.
//!
//! There is no TLS on the loopback address, no refresh token and no scope:
//! a token lasts until the person disconnects the app.
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use bytes::Bytes;
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::header::{HeaderName, HeaderValue, CONNECTION, ORIGIN};
use hyper::http::request::Parts;
use hyper::{HeaderMap, Method, Response, StatusCode};
use serde_json::{json, Value};
use subtle::ConstantTimeEq;
use tokio::time::timeout;
use url::form_urlencoded;

use crate::dispatch::Shared;
use crate::http::{self, has_type, not_allowed, only, read_body};
use crate::token::{random, sha256};
use crate::{Grant, Token, TokenHash};

mod client;
mod page;
mod pairing;

use client::Client;
pub(crate) use pairing::Pairings;
use pairing::{Begun, Guessed, Request, Taken};
pub use pairing::{Pairing, PairingEnd, PairingStep};

pub(crate) const AUTHORIZE: &str = "/authorize";
pub(crate) const TOKEN: &str = "/token";
pub(crate) const REGISTER: &str = "/register";
pub(crate) const RESOURCE_METADATA: &str = "/.well-known/oauth-protected-resource/mcp";
pub(crate) const RESOURCE_METADATA_ROOT: &str = "/.well-known/oauth-protected-resource";
pub(crate) const SERVER_METADATA: &str = "/.well-known/oauth-authorization-server";

const FORM: &str = "application/x-www-form-urlencoded";
const MAX_QUERY_BYTES: usize = 8 * 1024;
const MAX_PAGE_FORM_BYTES: usize = 4 * 1024;
const MAX_BODY_BYTES: usize = 16 * 1024;
const MAX_STATE_BYTES: usize = 1024;
/// The length of 32 bytes as base64url.
const CHALLENGE_BYTES: usize = 43;
const KEEP_LIMIT: Duration = Duration::from_secs(5);

const FETCH_SITE: HeaderName = HeaderName::from_static("sec-fetch-site");
const FETCH_MODE: HeaderName = HeaderName::from_static("sec-fetch-mode");
const FETCH_DEST: HeaderName = HeaderName::from_static("sec-fetch-dest");

type Answer = Response<Full<Bytes>>;

/// Tells the browser whenever a pairing ran out of time. Never ends.
pub(crate) async fn watch(shared: &Shared) {
    loop {
        shared.pairings.lapse().await;
        shared.tools.activity();
    }
}

/// Sent with a 401, so that an app finds its way here.
pub(crate) fn challenge(host: &str) -> String {
    format!("Bearer resource_metadata=\"http://{host}{RESOURCE_METADATA}\"")
}

pub(crate) fn resource_metadata(head: &Parts, host: &str) -> Answer {
    if head.method != Method::GET {
        return not_allowed("GET");
    }
    answer(
        StatusCode::OK,
        &json!({
            "resource": resource(host),
            "authorization_servers": [issuer(host)],
            "bearer_methods_supported": ["header"],
            "resource_name": "Zephium",
        }),
    )
}

pub(crate) fn server_metadata(head: &Parts, host: &str) -> Answer {
    if head.method != Method::GET {
        return not_allowed("GET");
    }
    let issuer = issuer(host);
    answer(
        StatusCode::OK,
        &json!({
            "issuer": issuer,
            "authorization_endpoint": format!("{issuer}{AUTHORIZE}"),
            "token_endpoint": format!("{issuer}{TOKEN}"),
            "registration_endpoint": format!("{issuer}{REGISTER}"),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code"],
            "code_challenge_methods_supported": ["S256"],
            "token_endpoint_auth_methods_supported": ["none"],
            "authorization_response_iss_parameter_supported": true,
        }),
    )
}

fn issuer(host: &str) -> String {
    format!("http://{host}")
}

fn resource(host: &str) -> String {
    format!("http://{host}{}", http::PATH)
}

fn is_our_resource(text: &str, port: u16) -> bool {
    http::own_hosts(port)
        .iter()
        .any(|host| resource(host) == text)
}

pub(crate) async fn register(shared: &Shared, head: &Parts, body: &mut Incoming) -> Answer {
    if head.method != Method::POST {
        return not_allowed("POST");
    }
    if !has_type(&head.headers, "application/json") {
        return refuse("invalid_client_metadata");
    }
    let claims = match read_body(body, MAX_BODY_BYTES).await {
        Ok(body) => serde_json::from_slice::<Value>(&body).unwrap_or_default(),
        Err(refused) => return refused,
    };
    if !claims.is_object() {
        return refuse("invalid_client_metadata");
    }
    let redirects = claims
        .get("redirect_uris")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let name = claims.get("client_name").and_then(Value::as_str);
    let Some(client) = Client::register(name, redirects, shared.port) else {
        return refuse("invalid_redirect_uri");
    };
    answer(
        StatusCode::CREATED,
        &json!({
            "client_id": client.id(),
            "client_name": client.name,
            "redirect_uris": client.redirects(),
            "grant_types": ["authorization_code"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
        }),
    )
}

/// The page an app sends the person to, and the form on it.
pub(crate) async fn authorize(
    shared: &Shared,
    head: &Parts,
    host: &str,
    body: &mut Incoming,
) -> Answer {
    match head.method {
        Method::GET => show(shared, head),
        Method::POST => typed(shared, head, host, body).await,
        _ => not_allowed("GET, POST"),
    }
}

/// Whether the browser says nothing about where a request comes from, or
/// says what is expected.
fn fetched(headers: &HeaderMap, name: &HeaderName, expected: &str) -> bool {
    !headers.contains_key(name) || only(headers, name).is_some_and(|value| value == expected)
}

fn show(shared: &Shared, head: &Parts) -> Answer {
    let headers = &head.headers;
    // Opened by an app or typed in, never by another page, a picture or a
    // frame.
    let opened_directly = !headers.contains_key(ORIGIN)
        && fetched(headers, &FETCH_SITE, "none")
        && fetched(headers, &FETCH_MODE, "navigate")
        && fetched(headers, &FETCH_DEST, "document");
    if !opened_directly {
        return page::say(
            StatusCode::FORBIDDEN,
            "Another page opened this one, which is not allowed. Open the address the app gave you yourself.",
        );
    }
    let query = head.uri.query().unwrap_or_default();
    if query.len() > MAX_QUERY_BYTES {
        return page::say(StatusCode::BAD_REQUEST, "The app's request is too long.");
    }
    let request = match read_request(query.as_bytes(), shared.port) {
        Ok(request) => request,
        Err(problem) => return page::say(StatusCode::BAD_REQUEST, problem),
    };
    match shared.pairings.begin(query, request) {
        Begun::Page(shown) => {
            shared.tools.activity();
            page::ask(&shown)
        }
        Begun::Ended(end) => {
            shared.tools.activity();
            page::ended(end)
        }
        Begun::NotOpen => page::not_open(),
    }
}

/// The parameters by name. `None` when one is there twice, since two readers
/// might then see two different requests.
fn parameters(text: &[u8]) -> Option<HashMap<String, String>> {
    let mut parameters = HashMap::new();
    for (name, value) in form_urlencoded::parse(text) {
        if parameters
            .insert(name.into_owned(), value.into_owned())
            .is_some()
        {
            return None;
        }
    }
    Some(parameters)
}

fn read_request(query: &[u8], port: u16) -> Result<Request, &'static str> {
    let mut parameters =
        parameters(query).ok_or("The app's request names something twice, so it was refused.")?;
    let mut read = |name: &str| parameters.remove(name);
    let client_id = read("client_id").unwrap_or_default();
    let client = Client::read(&client_id, port)
        .ok_or("Zephium does not know this app. Remove the server in the app and add it again.")?;
    let redirect_uri = read("redirect_uri").unwrap_or_default();
    let redirect = client
        .redirect(&redirect_uri, port)
        .ok_or("The app wants to return to an address it did not register.")?;
    let is_code = read("response_type").as_deref() == Some("code");
    let is_hashed = read("code_challenge_method").as_deref() == Some("S256");
    let challenge = read("code_challenge")
        .filter(|challenge| challenge.len() == CHALLENGE_BYTES && challenge.bytes().all(is_base64))
        .ok_or("The app did not send the proof Zephium needs.")?;
    if !is_code || !is_hashed {
        return Err("The app asks in a way Zephium does not support.");
    }
    let state = read("state");
    if state
        .as_ref()
        .is_some_and(|state| state.len() > MAX_STATE_BYTES)
    {
        return Err("The app's request is too long.");
    }
    let resource = read("resource");
    if !resource
        .as_ref()
        .is_none_or(|resource| is_our_resource(resource, port))
    {
        return Err("The app asks for something other than Zephium.");
    }
    Ok(Request {
        name: client.name,
        client_id,
        redirect_uri,
        redirect,
        challenge,
        state,
        resource,
    })
}

const fn is_base64(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
}

async fn typed(shared: &Shared, head: &Parts, host: &str, body: &mut Incoming) -> Answer {
    let headers = &head.headers;
    let from_our_page = only(headers, &ORIGIN).is_some_and(|origin| *origin == *issuer(host))
        && fetched(headers, &FETCH_SITE, "same-origin");
    if !from_our_page || !has_type(headers, FORM) {
        return page::say(
            StatusCode::FORBIDDEN,
            "Only Zephium's own page can send this.",
        );
    }
    let body = match read_body(body, MAX_PAGE_FORM_BYTES).await {
        Ok(body) => body,
        Err(refused) => return refused,
    };
    let Some(mut form) = parameters(&body) else {
        return page::say(StatusCode::BAD_REQUEST, "The form was sent twice over.");
    };
    let flow = form.remove("flow").unwrap_or_default();
    let mut code = form.remove("code").unwrap_or_default();
    // People group digits.
    code.retain(|c| !c.is_whitespace() && c != '-');
    let guessed = shared.pairings.guess(&flow, &code);
    if !matches!(guessed, Guessed::NoFlow) {
        shared.tools.activity();
    }
    match guessed {
        Guessed::Right { code, request } => page::go_to(&way_back(&request, &code, host)),
        Guessed::Wrong(shown) => page::ask(&shown),
        Guessed::Ended(end) => page::ended(end),
        Guessed::NoFlow => page::not_open(),
    }
}

fn way_back(request: &Request, code: &str, host: &str) -> String {
    let mut location = request.redirect.clone();
    {
        let mut query = location.query_pairs_mut();
        query.append_pair("code", code);
        if let Some(state) = &request.state {
            query.append_pair("state", state);
        }
        query.append_pair("iss", &issuer(host));
    }
    location.into()
}

/// Gives an app its token, once the browser has kept the grant for it.
pub(crate) async fn token(shared: &Arc<Shared>, head: &Parts, body: &mut Incoming) -> Answer {
    if head.method != Method::POST {
        return not_allowed("POST");
    }
    if !has_type(&head.headers, FORM) {
        return refuse("invalid_request");
    }
    let body = match read_body(body, MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(refused) => return refused,
    };
    let Some(form) = parameters(&body) else {
        return refuse("invalid_request");
    };
    let read = |name: &str| form.get(name).map(String::as_str);
    let Some(taken) = shared.pairings.take(read("code").unwrap_or_default()) else {
        return refuse(match read("grant_type") {
            Some("authorization_code") => "invalid_grant",
            _ => "unsupported_grant_type",
        });
    };
    let finishing = Finishing {
        shared: shared.clone(),
        taken,
        done: false,
    };
    let asked = &finishing.taken.request;
    let matches = read("grant_type") == Some("authorization_code")
        && read("client_id") == Some(&asked.client_id)
        && read("redirect_uri") == Some(&asked.redirect_uri)
        && read("resource").is_none_or(|resource| match &asked.resource {
            Some(asked) => asked == resource,
            None => is_our_resource(resource, shared.port),
        })
        && read("code_verifier").is_some_and(|verifier| proves(verifier, &asked.challenge));
    if !matches {
        return refuse("invalid_grant");
    }
    let Some((token, grant)) = new_grant(&asked.name) else {
        return answer(
            StatusCode::INTERNAL_SERVER_ERROR,
            &json!({"error": "server_error"}),
        );
    };
    let kept = timeout(KEEP_LIMIT, shared.tools.keep(grant)).await;
    if kept != Ok(true) {
        return answer(
            StatusCode::INTERNAL_SERVER_ERROR,
            &json!({"error": "server_error"}),
        );
    }
    if !finishing.connected() {
        // The person cancelled at the last moment.
        return refuse("access_denied");
    }
    answer(
        StatusCode::OK,
        &json!({"access_token": token.expose(), "token_type": "Bearer"}),
    )
}

/// Ends the pairing however the request for the token ends, also when the app
/// hangs up.
struct Finishing {
    shared: Arc<Shared>,
    taken: Taken,
    done: bool,
}

impl Finishing {
    fn connected(mut self) -> bool {
        self.done = true;
        self.end(PairingEnd::Connected)
    }

    fn end(&self, end: PairingEnd) -> bool {
        let current = self.shared.pairings.finish(&self.taken, end);
        self.shared.tools.activity();
        current
    }
}

impl Drop for Finishing {
    fn drop(&mut self) {
        if !self.done {
            self.end(PairingEnd::NotKept);
        }
    }
}

/// Whether this is the secret behind the hash the app sent at the start.
fn proves(verifier: &str, challenge: &str) -> bool {
    (43..=128).contains(&verifier.len())
        && URL_SAFE_NO_PAD
            .encode(sha256(verifier.as_bytes()))
            .as_bytes()
            .ct_eq(challenge.as_bytes())
            .into()
}

fn new_grant(name: &str) -> Option<(Token, Grant)> {
    const LETTERS: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let token = Token::generate()?;
    let id = random::<12>()?
        .iter()
        .filter_map(|byte| LETTERS.get(usize::from(byte % 32)))
        .map(|letter| char::from(*letter))
        .collect::<String>();
    let grant = Grant {
        id: format!("web-{id}"),
        name: Some(name.to_owned()),
        hash: TokenHash::of(&token),
    };
    Some((token, grant))
}

fn refuse(error: &str) -> Answer {
    answer(StatusCode::BAD_REQUEST, &json!({"error": error}))
}

/// Closes the connection too: whoever comes here is not let in yet and must
/// not keep a place.
fn answer(status: StatusCode, body: &Value) -> Answer {
    let mut response = http::respond(status, Some(body.clone()));
    response
        .headers_mut()
        .insert(CONNECTION, HeaderValue::from_static("close"));
    response
}
