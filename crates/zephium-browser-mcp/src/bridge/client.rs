//! One exchange with the server, on a connection of its own. Dropping the
//! future closes that connection, and the server then stops the call.
//!
//! The server goes first: it proves that it knows the token, on the same
//! connection, before the token is sent.
use std::future::Future;
use std::io;
use std::pin::pin;
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::client::conn::http1::{self, SendRequest};
use hyper::header::{HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE, HOST};
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::net::{TcpSocket, TcpStream};
use tokio::time::timeout;

use super::source::{Address, Connection};
use crate::hello::{self, Nonce};
use crate::http::{PROTOCOL_VERSION, SESSION_ID};
use crate::{token, TokenHash};

const CONNECT_LIMIT: Duration = Duration::from_secs(2);
const HELLO_LIMIT: Duration = Duration::from_secs(5);
/// Longer than any call may take on the server.
pub(super) const CALL_LIMIT: Duration = Duration::from_secs(300);
/// For everything else, which the server answers at once.
pub(super) const QUICK_LIMIT: Duration = Duration::from_secs(10);
const MAX_ANSWER_BYTES: usize = 32 * 1024 * 1024;
const MAX_HELLO_BYTES: usize = 4 * 1024;

/// The session a message belongs to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Session {
    pub(super) id: String,
    /// The protocol version that was agreed on.
    pub(super) version: String,
}

pub(super) struct Received {
    pub(super) status: StatusCode,
    pub(super) session: Option<String>,
    pub(super) body: Bytes,
}

/// In all of these but the last, neither the token nor the message was sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Failed {
    /// The connection details cannot be used.
    Unusable,
    /// Nobody answered the door.
    Refused,
    /// Somebody did, and then said nothing.
    Silent,
    /// Whoever answered does not know the token, so it is not Zephium.
    Stranger,
    /// The server does not know this token, or not any more.
    Unknown,
    /// It broke off on the way. The call may or may not have run.
    Lost,
}

type Sender = SendRequest<Full<Bytes>>;

pub(super) async fn send(
    connection: &Connection,
    method: Method,
    session: Option<&Session>,
    body: Bytes,
    limit: Duration,
) -> Result<Received, Failed> {
    let address = &Address::read(&connection.url).ok_or(Failed::Unusable)?;
    let request = request(connection, address, method, session, body).ok_or(Failed::Unusable)?;
    on_a_connection(address, |mut sender| async move {
        greet(&mut sender, connection, address).await?;
        // Closing now, the server has not seen anything yet.
        sender.ready().await.map_err(|_| Failed::Silent)?;
        timeout(limit, exchange(&mut sender, request))
            .await
            .ok()
            .flatten()
            .ok_or(Failed::Lost)
    })
    .await
}

/// Whether Zephium is there and knows the token.
pub(super) async fn meet(connection: &Connection) -> Result<(), Failed> {
    let address = &Address::read(&connection.url).ok_or(Failed::Unusable)?;
    on_a_connection(address, |mut sender| async move {
        greet(&mut sender, connection, address).await
    })
    .await
}

/// Opens a connection and keeps it going for as long as `talk` runs.
async fn on_a_connection<T, F>(
    address: &Address,
    talk: impl FnOnce(Sender) -> F,
) -> Result<T, Failed>
where
    F: Future<Output = Result<T, Failed>>,
{
    let stream = timeout(CONNECT_LIMIT, connect(address))
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or(Failed::Refused)?;
    let _ = stream.set_nodelay(true);
    let (sender, connection) = http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|_| Failed::Silent)?;
    let mut connection = pin!(connection);
    let mut talk = pin!(talk(sender));
    let mut open = true;
    loop {
        tokio::select! {
            result = &mut talk => return result,
            // The server may close before the last bytes were picked up here.
            _ = &mut connection, if open => open = false,
        }
    }
}

async fn connect(address: &Address) -> io::Result<TcpStream> {
    let socket = if address.socket.is_ipv4() {
        TcpSocket::new_v4()?
    } else {
        TcpSocket::new_v6()?
    };
    give_up_at_once(&socket);
    socket.connect(address.socket).await
}

/// Windows asks a closed port three times, which takes two seconds each time
/// Zephium is not there. On this computer the first answer is the right one.
#[cfg(target_os = "windows")]
fn give_up_at_once(socket: &TcpSocket) {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{
        WSAIoctl, SIO_TCP_INITIAL_RTO, SOCKET, TCP_INITIAL_RTO_NO_SYN_RETRANSMISSIONS,
        TCP_INITIAL_RTO_PARAMETERS,
    };

    let Ok(raw) = SOCKET::try_from(socket.as_raw_socket()) else {
        return;
    };
    let wanted = TCP_INITIAL_RTO_PARAMETERS {
        Rtt: TCP_INITIAL_RTO_NO_SYN_RETRANSMISSIONS,
        // The low byte of the same constant is what the field takes.
        MaxSynRetransmissions: TCP_INITIAL_RTO_NO_SYN_RETRANSMISSIONS as u8,
    };
    let mut written = 0u32;
    // SAFETY: `raw` is open for as long as `socket` is borrowed. The input
    // points at one initialised structure, whose size is passed, and the
    // count at a live `u32`. Without an overlapped structure the call is done
    // with both when it returns. A failure only leaves the slower default.
    unsafe {
        WSAIoctl(
            raw,
            SIO_TCP_INITIAL_RTO,
            std::ptr::from_ref(&wanted).cast(),
            size_of::<TCP_INITIAL_RTO_PARAMETERS>() as u32,
            std::ptr::null_mut(),
            0,
            &raw mut written,
            std::ptr::null_mut(),
            None,
        );
    }
}

#[cfg(not(target_os = "windows"))]
fn give_up_at_once(_: &TcpSocket) {}

async fn greet(
    sender: &mut Sender,
    connection: &Connection,
    address: &Address,
) -> Result<(), Failed> {
    let hash = TokenHash::of(&connection.token);
    let nonce: Nonce = token::random().ok_or(Failed::Unusable)?;
    let request = Request::builder()
        .uri(hello::PATH)
        .header(HOST, &address.host)
        .header(hello::KEY, hello::key_of(&hash))
        .header(hello::NONCE, hello::nonce_text(&nonce))
        .body(Full::default())
        .map_err(|_| Failed::Unusable)?;
    let asking = async {
        let response = sender.send_request(request).await.ok()?;
        let status = response.status();
        let proof = response.headers().get(hello::PROOF).cloned();
        // Read to its end, so that the connection can carry the next one.
        collect(response, MAX_HELLO_BYTES).await?;
        Some((status, proof))
    };
    let (status, proof) = timeout(HELLO_LIMIT, asking)
        .await
        .ok()
        .flatten()
        .ok_or(Failed::Silent)?;
    if status == StatusCode::UNAUTHORIZED {
        return Err(Failed::Unknown);
    }
    let proven = status == StatusCode::NO_CONTENT
        && proof.is_some_and(|proof| {
            hello::is_proof(&hash, &nonce, address.socket.port(), proof.as_bytes())
        });
    proven.then_some(()).ok_or(Failed::Stranger)
}

fn request(
    connection: &Connection,
    address: &Address,
    method: Method,
    session: Option<&Session>,
    body: Bytes,
) -> Option<Request<Full<Bytes>>> {
    let mut token = HeaderValue::from_str(&format!("Bearer {}", connection.token.expose())).ok()?;
    token.set_sensitive(true);
    let mut request = Request::builder()
        .method(method)
        .uri(&address.path)
        .header(HOST, &address.host)
        .header(AUTHORIZATION, token)
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json, text/event-stream");
    if let Some(session) = session {
        request = request
            .header(SESSION_ID, &session.id)
            .header(PROTOCOL_VERSION, &session.version);
    }
    request.body(Full::new(body)).ok()
}

async fn exchange(sender: &mut Sender, request: Request<Full<Bytes>>) -> Option<Received> {
    let response = sender.send_request(request).await.ok()?;
    let status = response.status();
    let session = response
        .headers()
        .get(SESSION_ID)
        .and_then(|id| id.to_str().ok())
        .map(str::to_owned);
    let body = collect(response, MAX_ANSWER_BYTES).await?;
    Some(Received {
        status,
        session,
        body,
    })
}

async fn collect(response: Response<Incoming>, max: usize) -> Option<Bytes> {
    let body = Limited::new(response.into_body(), max).collect().await;
    Some(body.ok()?.to_bytes())
}
