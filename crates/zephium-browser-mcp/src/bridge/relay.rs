//! Delivers messages, and quietly mends what a restart of Zephium breaks: a
//! new port or token is read again, and a lost session is opened again. Only
//! what certainly did not run is ever sent twice.
//!
//! While Zephium is closed the bridge speaks for it, and starts it once an
//! agent really wants to use the browser.
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use hyper::{Method, StatusCode};
use serde_json::{json, Value};
use tokio::sync::Semaphore;
use tokio::time::{sleep, timeout, Instant};

use super::client::{self, Failed, Received, Session, CALL_LIMIT, QUICK_LIMIT};
use super::note;
use super::source::{Connection, Problem, Source, Wake};
use crate::locked;
use crate::protocol::{offline, Offline};

/// How long Zephium may take to start.
const START_LIMIT: Duration = Duration::from_secs(25);
const START_POLL: Duration = Duration::from_millis(500);
/// Between two starts. A start that did not work is not tried over and over.
const WAKE_PAUSE: Duration = Duration::from_secs(60);
/// Zephium that answered this short a time ago was closed on purpose.
const JUST_CLOSED: Duration = Duration::from_secs(60);

/// Why a message got no answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Trouble {
    Source(Problem),
    /// Nobody is there, although the server is turned on.
    Closed,
    /// It was there a moment ago.
    JustClosed,
    /// It was started, but is not ready yet.
    Starting,
    NotStarted,
    /// Another program has the port.
    Stranger,
    /// Whoever has the port does not answer.
    Silent,
    /// The connection broke while the call was on its way.
    Lost,
    /// The lost session could not be opened again.
    NoSession,
    /// The answer made no sense.
    Odd,
}

impl Trouble {
    pub(super) fn sentence(self) -> &'static str {
        match self {
            Self::Source(Problem::Disabled) => "The browser server is off. Ask the user to turn it on in Zephium under Settings > Connections > Browser MCP server, then try again.",
            Self::Source(Problem::NotRunning) | Self::Closed => "Zephium is not running or its browser server is off. Ask the user to start Zephium and check Settings > Connections > Browser MCP server, then try again.",
            Self::Source(Problem::Unreadable) => "The connection details for Zephium cannot be used. Ask the user to copy the setup command again from Zephium under Settings > Connections > Browser MCP server.",
            Self::Source(Problem::Disconnected) => "This app was disconnected in Zephium. Ask the user to connect it again under Settings > Connections.",
            Self::JustClosed => "Zephium was closed a moment ago, probably by the user. Ask them before you go on, and let them open it again.",
            Self::Starting => "Zephium is starting. Try again in a few seconds.",
            Self::NotStarted => "Zephium is closed and could not be started. Ask the user to open it, then try again.",
            Self::Stranger => "Another program holds Zephium's port, so nothing was sent to it. Ask the user to close that program, or to choose another port in Zephium under Settings > Connections > Browser MCP server.",
            Self::Silent => "Zephium did not answer. Try again in a moment. If it stays that way, ask the user to restart Zephium.",
            Self::Lost => "The connection to Zephium broke before the answer came, so the call may have run. Take a snapshot to see the page as it is now.",
            Self::NoSession => "The session with Zephium ended and could not be opened again. Try again in a moment, or reconnect this MCP server.",
            Self::Odd => "Zephium gave an answer that could not be read.",
        }
    }
}

#[derive(Default)]
struct Link {
    connection: Option<Connection>,
    /// The agent's own initialize, to open the session again with.
    opening: Option<Value>,
    session: Option<Session>,
    /// When Zephium last answered a message.
    answered: Option<Instant>,
    woken: Option<Woken>,
}

#[derive(Clone, Copy)]
struct Woken {
    at: Instant,
    how: Wake,
}

pub(super) struct Relay {
    source: Arc<dyn Source>,
    link: Mutex<Link>,
    /// Held while a session is opened again, so that many calls that lost it
    /// together open one between them.
    reopening: Semaphore,
    /// Held by the call that waits for Zephium to start. The others wait for
    /// that one, so they start it only once.
    waking: Semaphore,
}

impl Relay {
    pub(super) fn new(source: Arc<dyn Source>) -> Self {
        Self {
            source,
            link: Mutex::default(),
            reopening: Semaphore::new(1),
            waking: Semaphore::new(1),
        }
    }

    /// Sends a message and returns its answer, if it gets one.
    pub(super) async fn deliver(&self, message: &Value) -> Result<Option<Value>, Trouble> {
        match self.pass_on(message).await {
            // Nothing was sent, so it can still be answered in another way.
            Err(Trouble::Closed) => {}
            answered => return answered,
        }
        match offline(message) {
            Offline::Answer(answer) => {
                let opens = message.get("method").and_then(Value::as_str) == Some("initialize");
                if opens && answer.get("result").is_some() {
                    // The session is opened once Zephium runs.
                    let mut link = locked(&self.link);
                    link.opening = Some(message.clone());
                    link.session = None;
                }
                Ok(Some(answer))
            }
            Offline::Silence => Ok(None),
            Offline::NeedsBrowser => {
                if locked(&self.link).opening.is_none() {
                    return Err(Trouble::NoSession);
                }
                self.wake().await?;
                match self.pass_on(message).await {
                    Err(Trouble::Closed) => Err(Trouble::Starting),
                    answered => answered,
                }
            }
        }
    }

    /// Waits until Zephium runs, and starts it unless that was tried within
    /// the last minute.
    async fn wake(&self) -> Result<(), Trouble> {
        let _turn = self.waking.acquire().await.map_err(|_| Trouble::Starting)?;
        // Another call may have waited for it already.
        if self.is_up().await? {
            return Ok(());
        }
        let now = Instant::now();
        let recent = {
            let link = locked(&self.link);
            if within(link.answered, now, JUST_CLOSED) {
                return Err(Trouble::JustClosed);
            }
            link.woken
                .filter(|woken| within(Some(woken.at), now, WAKE_PAUSE))
        };
        let woken = match recent {
            Some(woken) => woken,
            None => self.start(now).await,
        };
        match woken.how {
            Wake::No => return Err(Trouble::Closed),
            Wake::Failed => return Err(Trouble::NotStarted),
            Wake::JustClosed => {
                // No start was tried, so the next call may ask again.
                locked(&self.link).woken = None;
                return Err(Trouble::JustClosed);
            }
            Wake::Started | Wake::Starting => {}
        }
        while Instant::now() + START_POLL < woken.at + START_LIMIT {
            sleep(START_POLL).await;
            if self.is_up().await? {
                return Ok(());
            }
        }
        Err(Trouble::Starting)
    }

    async fn start(&self, at: Instant) -> Woken {
        // Written down first: this call may be cancelled on the way, and the
        // next one must not start Zephium a second time.
        let mut woken = Woken {
            at,
            how: Wake::Starting,
        };
        locked(&self.link).woken = Some(woken);
        let source = self.source.clone();
        let waking = tokio::task::spawn_blocking(move || source.wake());
        // One that takes too long may still come up later.
        if let Ok(ended) = timeout(START_LIMIT, waking).await {
            woken.how = ended.unwrap_or(Wake::Failed);
            if woken.how == Wake::Started {
                note("started Zephium");
            }
            locked(&self.link).woken = Some(woken);
        }
        woken
    }

    /// Whether Zephium answers now. Its address is read again every time,
    /// since a start can change it.
    async fn is_up(&self) -> Result<bool, Trouble> {
        let connection = self.read_connection().await?;
        match client::meet(&connection).await {
            Ok(()) => Ok(true),
            Err(Failed::Refused | Failed::Silent) => Ok(false),
            Err(failed) => Err(trouble(failed)),
        }
    }

    async fn pass_on(&self, message: &Value) -> Result<Option<Value>, Trouble> {
        let method = message.get("method").and_then(Value::as_str);
        let opens = method == Some("initialize");
        // A batch may hold calls as well.
        let limit = if message.is_array() || method == Some("tools/call") {
            CALL_LIMIT
        } else {
            QUICK_LIMIT
        };
        let body = Bytes::from(message.to_string());
        let mut session = if opens {
            None
        } else {
            let (session, opening) = {
                let link = locked(&self.link);
                (link.session.clone(), link.opening.is_some())
            };
            match session {
                // The agent opened it while Zephium was closed.
                None if opening => Some(self.reopen(None).await?),
                session => session,
            }
        };
        let mut received = self.post(session.as_ref(), body.clone(), limit).await?;
        // The server did not know the session, so nothing has run yet.
        if received.status == StatusCode::NOT_FOUND {
            if let Some(lost) = session {
                session = Some(self.reopen(Some(&lost)).await?);
                received = self.post(session.as_ref(), body, limit).await?;
            }
        }
        if opens {
            let answer = self.opened(message, &received)?;
            if answer.get("error").is_some() {
                // The server said no. There is nothing to go back to.
                locked(&self.link).session = None;
            }
            return Ok(Some(answer));
        }
        self.read(&received)
    }

    /// Like [`read_answer`]. Whoever answers nonsense is not Zephium, so the
    /// next message asks again where it is.
    fn read(&self, received: &Received) -> Result<Option<Value>, Trouble> {
        read_answer(received).inspect_err(|_| locked(&self.link).connection = None)
    }

    /// Ends the session, so that it leaves the list of connected agents.
    pub(super) async fn close(&self) {
        let (connection, session) = {
            let mut link = locked(&self.link);
            (link.connection.clone(), link.session.take())
        };
        if let (Some(connection), Some(session)) = (connection, session) {
            let _ = client::send(
                &connection,
                Method::DELETE,
                Some(&session),
                Bytes::new(),
                QUICK_LIMIT,
            )
            .await;
        }
    }

    /// Posts once, or a second time with fresh connection details when the
    /// first attempt did not get in.
    async fn post(
        &self,
        session: Option<&Session>,
        body: Bytes,
        limit: Duration,
    ) -> Result<Received, Trouble> {
        let connection = self.connection().await?;
        let first = client::send(&connection, Method::POST, session, body.clone(), limit).await;
        if !turned_away(&first) {
            return self.heard(first);
        }
        let connection = self.read_connection().await?;
        let second = client::send(&connection, Method::POST, session, body, limit).await;
        if matches!(&second, Ok(received) if received.status == StatusCode::UNAUTHORIZED) {
            return Err(trouble(Failed::Unknown));
        }
        self.heard(second)
    }

    /// Only Zephium gets this far: it has shown that it knows the token.
    fn heard(&self, result: Result<Received, Failed>) -> Result<Received, Trouble> {
        if result.is_ok() {
            locked(&self.link).answered = Some(Instant::now());
        }
        result.map_err(trouble)
    }

    async fn connection(&self) -> Result<Connection, Trouble> {
        let known = locked(&self.link).connection.clone();
        match known {
            Some(connection) => Ok(connection),
            None => self.read_connection().await,
        }
    }

    async fn read_connection(&self) -> Result<Connection, Trouble> {
        let source = self.source.clone();
        let read = tokio::task::spawn_blocking(move || source.connection())
            .await
            .unwrap_or(Err(Problem::Unreadable));
        locked(&self.link).connection = read.as_ref().ok().cloned();
        read.map_err(Trouble::Source)
    }

    /// Opens a new session in place of one the server no longer knows, or of
    /// one that was never opened.
    async fn reopen(&self, lost: Option<&Session>) -> Result<Session, Trouble> {
        let _turn = self
            .reopening
            .acquire()
            .await
            .map_err(|_| Trouble::NoSession)?;
        let opening = {
            let link = locked(&self.link);
            match &link.session {
                Some(session) if Some(session) != lost => return Ok(session.clone()),
                _ => link.opening.clone(),
            }
        };
        let opening = opening.ok_or(Trouble::NoSession)?;
        let received = self
            .post(None, Bytes::from(opening.to_string()), QUICK_LIMIT)
            .await?;
        let answer = self.opened(&opening, &received)?;
        if answer.get("error").is_some() {
            // Such as too many agents. The lost session stays, so that the
            // next message tries again.
            return Err(Trouble::NoSession);
        }
        let session = locked(&self.link)
            .session
            .clone()
            .ok_or(Trouble::NoSession)?;
        let ready = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        self.post(Some(&session), Bytes::from(ready.to_string()), QUICK_LIMIT)
            .await?;
        note("connected to Zephium");
        Ok(session)
    }

    /// Takes over the session an initialize opened, and returns its answer.
    fn opened(&self, opening: &Value, received: &Received) -> Result<Value, Trouble> {
        // Only a wrong path is answered this way when no session was sent.
        if received.status == StatusCode::NOT_FOUND {
            locked(&self.link).connection = None;
            return Err(Trouble::Source(Problem::Unreadable));
        }
        let answer = self.read(received)?.ok_or(Trouble::Odd)?;
        let version = answer
            .pointer("/result/protocolVersion")
            .and_then(Value::as_str);
        if let (Some(id), Some(version)) = (&received.session, version) {
            let mut link = locked(&self.link);
            link.session = Some(Session {
                id: id.clone(),
                version: version.to_owned(),
            });
            link.opening = Some(opening.clone());
        } else if answer.get("error").is_none() {
            return Err(Trouble::Odd);
        }
        Ok(answer)
    }
}

fn within(earlier: Option<Instant>, now: Instant, limit: Duration) -> bool {
    earlier.is_some_and(|earlier| now.saturating_duration_since(earlier) < limit)
}

/// Whether the server never looked at the message: it was not there, it did
/// not accept the token, or the details were no use to begin with. All of
/// them can mean that the details are out of date.
fn turned_away(result: &Result<Received, Failed>) -> bool {
    match result {
        Ok(received) => received.status == StatusCode::UNAUTHORIZED,
        Err(failed) => *failed != Failed::Lost,
    }
}

fn trouble(failed: Failed) -> Trouble {
    match failed {
        Failed::Unusable => Trouble::Source(Problem::Unreadable),
        Failed::Unknown => Trouble::Source(Problem::Disconnected),
        Failed::Refused => Trouble::Closed,
        Failed::Silent => Trouble::Silent,
        Failed::Stranger => Trouble::Stranger,
        Failed::Lost => Trouble::Lost,
    }
}

/// The JSON-RPC answer in a response, whatever its status: refusals carry one
/// as well. Only an empty body means that none is due.
fn read_answer(received: &Received) -> Result<Option<Value>, Trouble> {
    if received.body.is_empty() && received.status.is_success() {
        return Ok(None);
    }
    let answer: Value = serde_json::from_slice(&received.body).map_err(|_| Trouble::Odd)?;
    let is_answer = |answer: &Value| {
        answer.get("jsonrpc").is_some()
            && (answer.get("result").is_some() || answer.get("error").is_some())
    };
    let readable = match &answer {
        Value::Array(answers) => !answers.is_empty() && answers.iter().all(is_answer),
        answer => is_answer(answer),
    };
    readable.then_some(Some(answer)).ok_or(Trouble::Odd)
}
