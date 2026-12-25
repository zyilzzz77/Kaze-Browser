//! The running server.
use std::fmt;
use std::io;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, OwnedSemaphorePermit, Semaphore};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{sleep, timeout};

use crate::audit::ActionView;
use crate::dispatch::Shared;
use crate::http::{self, stopping};
use crate::session::ClientView;
use crate::signin::{self, Pairing};
use crate::tools::BrowserTools;
use crate::{listener, locked, peer, Grant};

const MAX_CONNECTIONS: usize = 32;
const STOP_LIMIT: Duration = Duration::from_secs(2);
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartError {
    /// Another program has the port, or Windows keeps it for itself.
    PortInUse,
    Unavailable,
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::PortInUse => "the port is in use",
            Self::Unavailable => "the server could not start",
        })
    }
}

impl std::error::Error for StartError {}

impl From<io::Error> for StartError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            // Windows says "denied" for a port held exclusively or reserved.
            io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied => Self::PortInUse,
            _ => Self::Unavailable,
        }
    }
}

/// A running server. Dropping it stops it at once; [`Server::stop`] is kinder.
pub struct Server {
    shared: Arc<Shared>,
    stop: watch::Sender<bool>,
    accepting: Option<JoinHandle<()>>,
}

impl Server {
    /// Starts listening on 127.0.0.1. Port 0 picks a free one. Must be called
    /// inside a Tokio runtime with time and network enabled.
    pub async fn start(
        port: u16,
        grants: Vec<Grant>,
        tools: Arc<dyn BrowserTools>,
    ) -> Result<Self, StartError> {
        let listener = listener::bind(port)?;
        let port = listener.local_addr()?.port();
        let shared = Arc::new(Shared::new(port, grants, tools));
        let (stop, stopped) = watch::channel(false);
        let accepting = tokio::spawn(accept(
            listener,
            shared.clone(),
            stopped,
            peer::same_account,
        ));
        Ok(Self {
            shared,
            stop,
            accepting: Some(accepting),
        })
    }

    pub fn port(&self) -> u16 {
        self.shared.port
    }

    /// Agents that were seen in the last five minutes or have a call running,
    /// the most recent first.
    pub fn clients(&self) -> Vec<ClientView> {
        self.shared.sessions.views()
    }

    /// The last twenty calls, newest first.
    pub fn actions(&self) -> Vec<ActionView> {
        locked(&self.shared.audit).views()
    }

    /// From now on only these grants are accepted. Sessions whose grant is
    /// gone or has another token end at once, with their running calls; the
    /// others go on.
    pub fn allow(&self, grants: Vec<Grant>) {
        self.shared.allow(grants);
    }

    /// Which grants let a request in since the start, and when the last time
    /// was, in Unix milliseconds.
    pub fn last_used(&self) -> Vec<(String, u64)> {
        self.shared.sessions.last_used()
    }

    /// Lets one app sign in by address within the next five minutes. A
    /// pairing that is still open ends. `false` when the system has no
    /// randomness to make a code from.
    pub fn open_pairing(&self) -> bool {
        let opened = self.shared.pairings.open();
        self.shared.tools.activity();
        opened
    }

    /// Ends the pairing, or forgets how the last one ended.
    pub fn close_pairing(&self) {
        self.shared.pairings.close();
        self.shared.tools.activity();
    }

    /// The pairing that is open, or how the last one ended a moment ago.
    pub fn pairing(&self) -> Option<Pairing> {
        self.shared.pairings.view()
    }

    /// Ends every session and every running call. Agents that still have a
    /// token can connect again.
    pub fn disconnect(&self) {
        self.shared.end_sessions();
    }

    /// Stops listening, ends every call and closes every connection, within
    /// two seconds. The port is free afterwards.
    pub async fn stop(mut self) {
        self.stop.send_replace(true);
        self.shared.end_sessions();
        if let Some(accepting) = self.accepting.take() {
            let _ = accepting.await;
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(accepting) = self.accepting.take() {
            // The task owns the listener and the connections.
            accepting.abort();
        }
    }
}

async fn accept(
    listener: TcpListener,
    shared: Arc<Shared>,
    mut stop: watch::Receiver<bool>,
    rule: peer::Rule,
) {
    let places = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let mut connections = JoinSet::new();
    let mut lapses = pin!(signin::watch(&shared));
    loop {
        let (stream, place) = tokio::select! {
            () = stopping(&mut stop) => break,
            () = &mut lapses => break,
            next = next_connection(&listener, &places) => match next {
                Some(next) => next,
                None => break,
            },
        };
        while connections.try_join_next().is_some() {}
        let (shared, stop) = (shared.clone(), stop.clone());
        connections.spawn(async move {
            // Before anything is read. A stranger is told nothing.
            if peer::is_heard(&stream, rule).await {
                http::serve(stream, shared, stop).await;
            }
            drop(place);
        });
    }
    drop(listener);
    let finished = async { while connections.join_next().await.is_some() {} };
    let _ = timeout(STOP_LIMIT, finished).await;
    connections.shutdown().await;
}

/// Takes a place first: past the limit, connections wait in the system's own
/// short queue. `None` never happens while the places are open.
async fn next_connection(
    listener: &TcpListener,
    places: &Arc<Semaphore>,
) -> Option<(TcpStream, OwnedSemaphorePermit)> {
    let place = places.clone().acquire_owned().await.ok()?;
    loop {
        match listener.accept().await {
            Ok((stream, _)) => return Some((stream, place)),
            // A client that already left, or no handles to spare for now.
            Err(_) => sleep(ACCEPT_RETRY).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;
    use crate::{Caller, ToolCall, ToolFuture};

    struct Nothing;

    impl BrowserTools for Nothing {
        fn js_allowed(&self) -> bool {
            false
        }

        fn call(&self, _caller: Caller, _call: ToolCall) -> ToolFuture {
            Box::pin(std::future::pending())
        }

        fn activity(&self) {}
    }

    /// What a client hears that asks for the one page anybody may read.
    async fn heard_under(rule: peer::Rule) -> String {
        let listener = listener::bind(0).unwrap();
        let address = listener.local_addr().unwrap();
        let shared = Arc::new(Shared::new(address.port(), Vec::new(), Arc::new(Nothing)));
        let (_stop, stopped) = watch::channel(false);
        let accepting = tokio::spawn(accept(listener, shared, stopped, rule));
        let mut stream = TcpStream::connect(address).await.unwrap();
        let ask = format!(
            "GET {} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n",
            signin::SERVER_METADATA
        );
        // Either may fail once the server has hung up.
        let _ = stream.write_all(ask.as_bytes()).await;
        let mut heard = Vec::new();
        let _ = timeout(Duration::from_secs(10), stream.read_to_end(&mut heard))
            .await
            .expect("the server hangs up");
        accepting.abort();
        String::from_utf8(heard).unwrap()
    }

    #[tokio::test]
    async fn a_program_of_another_account_hears_nothing() {
        assert_eq!(heard_under(|_, _| false).await, "");
        // The rule is told who called, and where.
        let told = |theirs: SocketAddr, ours: SocketAddr| {
            theirs != ours && theirs.ip().is_loopback() && ours.ip().is_loopback()
        };
        assert!(heard_under(told).await.starts_with("HTTP/1.1 200"));
        // The real rule lets this account's own programs in.
        let heard = heard_under(peer::same_account).await;
        assert!(heard.starts_with("HTTP/1.1 200"), "{heard}");
    }

    #[test]
    fn the_running_server_asks_whose_program_it_is() {
        let start = include_str!("server.rs")
            .split("pub async fn start(")
            .nth(1)
            .and_then(|rest| rest.split("pub fn port(").next())
            .unwrap();
        assert!(start.contains("peer::same_account"));
    }
}
