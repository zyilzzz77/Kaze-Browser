//! The HTTP side: who gets in, and how much they may send.
//!
//! A web page can reach this port too, directly or through a name that
//! resolves to this computer. It cannot leave out the `Origin` header of a
//! request that matters, nor pretend a different `Host`, so those two are
//! checked before anything else, and no CORS header is ever sent. Only the
//! form on our own sign-in page may have an origin.
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full, LengthLimitError, Limited};
use hyper::body::{Body, Incoming};
use hyper::header::{
    HeaderName, HeaderValue, ALLOW, AUTHORIZATION, CACHE_CONTROL, CONNECTION, CONTENT_ENCODING,
    CONTENT_TYPE, EXPECT, HOST, ORIGIN, WWW_AUTHENTICATE,
};
use hyper::http::request::Parts;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{HeaderMap, Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::Value;
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio::time::timeout;

use crate::dispatch::Shared;
use crate::grants::Pass;
use crate::protocol::{self, Envelope, Reply};
use crate::{hello, signin, MAX_MESSAGE_BYTES};

pub(crate) const PATH: &str = "/mcp";
pub(crate) const SESSION_ID: HeaderName = HeaderName::from_static("mcp-session-id");
pub(crate) const PROTOCOL_VERSION: HeaderName = HeaderName::from_static("mcp-protocol-version");

/// For the head of a request, and for a connection with nothing to do.
const HEAD_LIMIT: Duration = Duration::from_secs(30);
const BODY_LIMIT: Duration = Duration::from_secs(15);
const MAX_HEAD_BYTES: usize = 32 * 1024;
/// For a body nobody wants.
const DISCARD_LIMIT: Duration = Duration::from_secs(1);
const MAX_DISCARDED_BYTES: usize = 8 * MAX_MESSAGE_BYTES;

/// Serves one connection until it closes or the server stops.
pub(crate) async fn serve(stream: TcpStream, shared: Arc<Shared>, mut stop: watch::Receiver<bool>) {
    // Answers are small and wanted at once.
    let _ = stream.set_nodelay(true);
    let service = service_fn(move |request| {
        let shared = shared.clone();
        async move { Ok::<_, Infallible>(answer(&shared, request).await) }
    });
    let connection = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEAD_LIMIT)
        .max_buf_size(MAX_HEAD_BYTES)
        .serve_connection(TokioIo::new(stream), service);
    tokio::pin!(connection);
    // A connection that fails has nobody left to tell.
    tokio::select! {
        _ = connection.as_mut() => {}
        () = stopping(&mut stop) => {
            connection.as_mut().graceful_shutdown();
            let _ = connection.await;
        }
    }
}

/// Waits for the server to stop.
pub(crate) async fn stopping(stop: &mut watch::Receiver<bool>) {
    // An error means the server is gone, which is a stop as well.
    let _ = stop.wait_for(|stop| *stop).await;
}

async fn answer(shared: &Arc<Shared>, request: Request<Incoming>) -> Response<Full<Bytes>> {
    let (head, mut body) = request.into_parts();
    let response = decide(shared, &head, &mut body).await;
    // A client that waits for permission to send its body was not given it.
    if !body.is_end_stream() && !head.headers.contains_key(EXPECT) {
        let _ = timeout(DISCARD_LIMIT, discard(&mut body)).await;
    }
    response
}

/// Closing a connection with unread bytes resets it, and the client may then
/// never see why it was refused. So a little more is read, within limits.
async fn discard(body: &mut Incoming) {
    let mut read = 0usize;
    while let Some(Ok(frame)) = body.frame().await {
        read = read.saturating_add(frame.data_ref().map_or(0, Bytes::len));
        if read > MAX_DISCARDED_BYTES {
            return;
        }
    }
}

async fn decide(shared: &Arc<Shared>, head: &Parts, body: &mut Incoming) -> Response<Full<Bytes>> {
    let Some(host) = own_host(shared.port, head) else {
        return refusal(StatusCode::FORBIDDEN, "Connect to 127.0.0.1 or localhost.");
    };
    let mut response = route(shared, head, &host, body).await;
    if response.status() == StatusCode::UNAUTHORIZED {
        if let Ok(challenge) = HeaderValue::from_str(&signin::challenge(&host)) {
            response.headers_mut().insert(WWW_AUTHENTICATE, challenge);
        }
    }
    response
}

async fn route(
    shared: &Arc<Shared>,
    head: &Parts,
    host: &str,
    body: &mut Incoming,
) -> Response<Full<Bytes>> {
    let path = head.uri.path();
    if path == signin::AUTHORIZE {
        // The one place a browser belongs. It checks the origin itself.
        return signin::authorize(shared, head, host, body).await;
    }
    if head.headers.contains_key(ORIGIN) {
        return refusal(StatusCode::FORBIDDEN, "Web pages may not use this server.");
    }
    match path {
        PATH => mcp(shared, head, body).await,
        hello::PATH => prove(shared, head),
        signin::TOKEN => signin::token(shared, head, body).await,
        signin::REGISTER => signin::register(shared, head, body).await,
        signin::RESOURCE_METADATA | signin::RESOURCE_METADATA_ROOT => {
            signin::resource_metadata(head, host)
        }
        signin::SERVER_METADATA => signin::server_metadata(head, host),
        _ => refusal(StatusCode::NOT_FOUND, "There is nothing here."),
    }
}

async fn mcp(shared: &Arc<Shared>, head: &Parts, body: &mut Incoming) -> Response<Full<Bytes>> {
    let Some(pass) = pass(shared, &head.headers) else {
        return refusal(
            StatusCode::UNAUTHORIZED,
            "The access token is missing or wrong.",
        );
    };
    match head.method {
        Method::POST => post(shared, &pass, &head.headers, body).await,
        Method::DELETE => delete(shared, &pass, &head.headers),
        // There is no event stream to GET: every answer comes with its POST.
        _ => not_allowed("POST, DELETE"),
    }
}

pub(crate) fn not_allowed(allowed: &'static str) -> Response<Full<Bytes>> {
    let mut response = refusal(
        StatusCode::METHOD_NOT_ALLOWED,
        "This method is not allowed here.",
    );
    response
        .headers_mut()
        .insert(ALLOW, HeaderValue::from_static(allowed));
    response
}

/// Shows the bridge that this server knows the token, without either of them
/// saying it. The connection stays open for what the bridge came for.
fn prove(shared: &Shared, head: &Parts) -> Response<Full<Bytes>> {
    if head.method != Method::GET {
        return not_allowed("GET");
    }
    let key = text(&head.headers, &hello::KEY);
    let nonce = text(&head.headers, &hello::NONCE).and_then(hello::read_nonce);
    let (Some(key), Some(nonce)) = (key, nonce) else {
        return refusal(StatusCode::BAD_REQUEST, "This is for Zephium's own bridge.");
    };
    let proof = shared
        .sessions
        .known(key)
        .and_then(|hash| HeaderValue::from_str(&hello::prove(&hash, &nonce, shared.port)).ok());
    let Some(proof) = proof else {
        return refusal(StatusCode::UNAUTHORIZED, "This token is not known here.");
    };
    let mut response = respond(StatusCode::NO_CONTENT, None);
    response.headers_mut().insert(hello::PROOF, proof);
    response
}

/// The names this server goes by.
pub(crate) fn own_hosts(port: u16) -> [String; 2] {
    [format!("127.0.0.1:{port}"), format!("localhost:{port}")]
}

/// Which of our names the request used, or `None` when it used another one.
/// Checked before anything else.
fn own_host(port: u16, head: &Parts) -> Option<String> {
    let sent = only(&head.headers, &HOST)?.as_bytes();
    let host = own_hosts(port)
        .into_iter()
        .find(|ours| ours.as_bytes() == sent)?;
    // A request line can name a host of its own.
    head.uri
        .authority()
        .is_none_or(|authority| authority.as_str() == host)
        .then_some(host)
}

/// The value of a header that was sent exactly once.
pub(crate) fn only<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Option<&'a HeaderValue> {
    let mut values = headers.get_all(name).iter();
    let first = values.next()?;
    values.next().is_none().then_some(first)
}

fn text<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Option<&'a str> {
    only(headers, name)?.to_str().ok()
}

fn pass(shared: &Shared, headers: &HeaderMap) -> Option<Pass> {
    only(headers, &AUTHORIZATION)
        .map(HeaderValue::as_bytes)
        .and_then(|value| value.split_at_checked(b"Bearer ".len()))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case(b"Bearer "))
        .and_then(|(_, token)| shared.sessions.admit(token))
}

async fn post(
    shared: &Arc<Shared>,
    pass: &Pass,
    headers: &HeaderMap,
    body: &mut Incoming,
) -> Response<Full<Bytes>> {
    if !has_type(headers, "application/json") {
        return refusal(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "The body must be plain application/json.",
        );
    }
    let envelope = match envelope(headers) {
        Some(envelope) => envelope,
        None => {
            return refusal(
                StatusCode::BAD_REQUEST,
                "An MCP header is repeated or malformed.",
            )
        }
    };
    match read_body(body, MAX_MESSAGE_BYTES).await {
        Ok(body) => render(protocol::post(shared, pass, envelope, &body).await),
        Err(refused) => refused,
    }
}

/// Whether the body is of this type, and not packed in any way.
pub(crate) fn has_type(headers: &HeaderMap, kind: &str) -> bool {
    text(headers, &CONTENT_TYPE)
        .and_then(|value| value.split(';').next())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case(kind))
        && !headers.contains_key(CONTENT_ENCODING)
}

/// The whole body, or the refusal of one that is too long or too slow.
pub(crate) async fn read_body(
    body: &mut Incoming,
    max: usize,
) -> Result<Bytes, Response<Full<Bytes>>> {
    match timeout(BODY_LIMIT, Limited::new(body, max).collect()).await {
        Ok(Ok(body)) => Ok(body.to_bytes()),
        Ok(Err(error)) if error.is::<LengthLimitError>() => Err(refusal(
            StatusCode::PAYLOAD_TOO_LARGE,
            "The body is too long.",
        )),
        Ok(Err(_)) => Err(refusal(
            StatusCode::BAD_REQUEST,
            "The body did not arrive whole.",
        )),
        Err(_) => Err(refusal(
            StatusCode::REQUEST_TIMEOUT,
            "The body took too long.",
        )),
    }
}

/// `None` when a header is there but cannot be read.
fn envelope(headers: &HeaderMap) -> Option<Envelope> {
    let read = |name: &HeaderName| {
        if !headers.contains_key(name) {
            return Some(None);
        }
        Some(Some(text(headers, name)?.to_owned()))
    };
    Some(Envelope {
        session: read(&SESSION_ID)?,
        version: read(&PROTOCOL_VERSION)?,
    })
}

fn delete(shared: &Shared, pass: &Pass, headers: &HeaderMap) -> Response<Full<Bytes>> {
    match envelope(headers).and_then(|envelope| envelope.session) {
        None => refusal(
            StatusCode::BAD_REQUEST,
            "The Mcp-Session-Id header is missing.",
        ),
        Some(session) if shared.sessions.close(pass, &session) => {
            shared.tools.activity();
            respond(StatusCode::NO_CONTENT, None)
        }
        Some(_) => refusal(StatusCode::NOT_FOUND, "This session has already ended."),
    }
}

fn render(reply: Reply) -> Response<Full<Bytes>> {
    let mut response = respond(reply.status, reply.body);
    if let Some(session) = reply
        .session
        .and_then(|session| HeaderValue::from_str(&session).ok())
    {
        response.headers_mut().insert(SESSION_ID, session);
    }
    response
}

/// A refusal also ends the connection, so that one which is not let in
/// cannot keep a place. The body is one an MCP client can read.
fn refusal(status: StatusCode, message: &str) -> Response<Full<Bytes>> {
    let body = protocol::error(Value::Null, protocol::INVALID_REQUEST, message);
    let mut response = respond(status, Some(body));
    response
        .headers_mut()
        .insert(CONNECTION, HeaderValue::from_static("close"));
    response
}

pub(crate) fn respond(status: StatusCode, body: Option<Value>) -> Response<Full<Bytes>> {
    let has_body = body.is_some();
    let bytes = body.map(|body| Bytes::from(body.to_string()));
    let mut response = Response::new(Full::new(bytes.unwrap_or_default()));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if has_body {
        response
            .headers_mut()
            .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    }
    response
}
