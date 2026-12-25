//! Who is connected, and which of their calls are running.
use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::oneshot;

use crate::audit::{unix_ms, whole_ms};
use crate::grants::Pass;
use crate::{hello, locked, token, Caller, Grant, TokenHash};

pub(crate) const MAX_SESSIONS: usize = 16;
const SHOWN: Duration = Duration::from_secs(5 * 60);

/// One connected agent, for the settings page and the toolbar.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClientView {
    /// The id of its grant.
    pub app: String,
    pub client: String,
    pub version: Option<String>,
    /// It has a call running right now.
    pub busy: bool,
    /// Unix milliseconds.
    pub last_seen_ms: u64,
}

/// Why a running call has to end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Stopped {
    /// The agent cancelled it and expects no answer.
    ByAgent,
    /// The session is gone: the person disconnected it, or the server stops.
    Disconnected,
}

struct Running {
    serial: u64,
    /// Sending means the agent cancelled; dropping means the session ended.
    stop: oneshot::Sender<()>,
}

struct Session {
    pass: Pass,
    caller: Caller,
    protocol: &'static str,
    seen: Instant,
    running: HashMap<String, Running>,
}

/// The grants and the sessions share one lock, so no session is ever open
/// for a grant that is gone.
#[derive(Default)]
struct Table {
    grants: Vec<Grant>,
    /// When each grant last let a request in, in Unix milliseconds.
    used: HashMap<String, u64>,
    sessions: HashMap<String, Session>,
    next: u64,
}

impl Table {
    fn grant_of(&self, pass: &Pass) -> Option<&Grant> {
        self.grants
            .iter()
            .find(|grant| grant.id == pass.grant && grant.hash == pass.hash)
    }

    /// The session, if this grant opened it. To any other it does not exist.
    fn session_of(&mut self, pass: &Pass, id: &str) -> Option<&mut Session> {
        self.sessions
            .get_mut(id)
            .filter(|session| session.pass == *pass)
    }

    /// The session that ends when there is no place for a new one: the
    /// quietest of the app that has the most, but never one with work
    /// running. An app that opens one after another pushes out only its own.
    fn to_make_room(&self, pass: &Pass) -> Option<String> {
        let held = |grant: &str| {
            let sessions = self.sessions.values();
            sessions
                .filter(|session| session.pass.grant == grant)
                .count()
        };
        let own = held(&pass.grant);
        self.sessions
            .iter()
            .filter(|(_, session)| session.running.is_empty())
            .map(|(id, session)| (held(&session.pass.grant), Reverse(session.seen), id))
            .filter(|(held, ..)| *held >= own)
            .max()
            .map(|(_, _, id)| id.clone())
    }
}

#[derive(Clone, Default)]
pub(crate) struct Sessions(Arc<Mutex<Table>>);

/// What a request needs to know about its session.
pub(crate) struct Seen {
    pub(crate) caller: Caller,
    pub(crate) protocol: &'static str,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum NotOpened {
    /// The grant ended after it let the request in.
    Revoked,
    /// Every session has work running.
    Full,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum NotRegistered {
    /// The session ended.
    Gone,
    /// The id belongs to a call that is still running.
    SameId,
}

impl Sessions {
    /// Lets a request in if it brought the token of a grant.
    pub(crate) fn admit(&self, presented: &[u8]) -> Option<Pass> {
        let hash = TokenHash::of_presented(presented);
        let mut table = locked(&self.0);
        let grant = table
            .grants
            .iter()
            .find(|grant| grant.hash == hash)?
            .id
            .clone();
        table.used.insert(grant.clone(), unix_ms());
        Some(Pass { grant, hash })
    }

    /// The token hash a caller of `/hello` means.
    pub(crate) fn known(&self, key: &str) -> Option<TokenHash> {
        locked(&self.0)
            .grants
            .iter()
            .find(|grant| hello::is_key_of(&grant.hash, key))
            .map(|grant| grant.hash.clone())
    }

    /// Replaces the grants. Sessions whose grant is gone or has another token
    /// end, and with them their running calls.
    pub(crate) fn allow(&self, grants: Vec<Grant>) {
        let mut table = locked(&self.0);
        let Table {
            grants: known,
            used,
            sessions,
            ..
        } = &mut *table;
        *known = grants;
        used.retain(|id, _| known.iter().any(|grant| grant.id == *id));
        sessions.retain(|_, session| {
            known
                .iter()
                .any(|grant| grant.id == session.pass.grant && grant.hash == session.pass.hash)
        });
    }

    pub(crate) fn last_used(&self) -> Vec<(String, u64)> {
        let table = locked(&self.0);
        let mut used: Vec<_> = table
            .used
            .iter()
            .map(|(id, at)| (id.clone(), *at))
            .collect();
        used.sort();
        used
    }

    /// Opens a session and returns its id. When the table is full an idle one
    /// makes room.
    pub(crate) fn open(
        &self,
        pass: &Pass,
        client: String,
        version: Option<String>,
        protocol: &'static str,
    ) -> Result<String, NotOpened> {
        let id = token::random_text().ok_or(NotOpened::Full)?;
        let mut table = locked(&self.0);
        // The body of a request can take long to arrive after its token was
        // checked.
        let client = match table.grant_of(pass) {
            Some(grant) => grant.name.clone().unwrap_or(client),
            None => return Err(NotOpened::Revoked),
        };
        if table.sessions.len() >= MAX_SESSIONS {
            let quiet = table.to_make_room(pass).ok_or(NotOpened::Full)?;
            table.sessions.remove(&quiet);
        }
        let caller = Caller {
            session: id.clone(),
            app: pass.grant.clone(),
            client,
            version,
        };
        table.sessions.insert(
            id.clone(),
            Session {
                pass: pass.clone(),
                caller,
                protocol,
                seen: Instant::now(),
                running: HashMap::new(),
            },
        );
        Ok(id)
    }

    pub(crate) fn see(&self, pass: &Pass, id: &str) -> Option<Seen> {
        let mut table = locked(&self.0);
        let session = table.session_of(pass, id)?;
        session.seen = Instant::now();
        Some(Seen {
            caller: session.caller.clone(),
            protocol: session.protocol,
        })
    }

    pub(crate) fn close(&self, pass: &Pass, id: &str) -> bool {
        let mut table = locked(&self.0);
        table.session_of(pass, id).is_some() && table.sessions.remove(id).is_some()
    }

    /// Ends every session, and with them every running call.
    pub(crate) fn close_all(&self) {
        locked(&self.0).sessions.clear();
    }

    pub(crate) fn register(
        &self,
        pass: &Pass,
        session: &str,
        request: &Value,
    ) -> Result<RunningCall, NotRegistered> {
        // As JSON, so that 1 and "1" stay different ids.
        let request = request.to_string();
        let (stop, stopped) = oneshot::channel();
        let mut table = locked(&self.0);
        let serial = table.next;
        table.next = table.next.wrapping_add(1);
        let entry = table.session_of(pass, session).ok_or(NotRegistered::Gone)?;
        if entry.running.contains_key(&request) {
            return Err(NotRegistered::SameId);
        }
        entry
            .running
            .insert(request.clone(), Running { serial, stop });
        drop(table);
        Ok(RunningCall {
            sessions: self.clone(),
            session: session.to_owned(),
            request,
            serial,
            stopped,
        })
    }

    pub(crate) fn cancel(&self, pass: &Pass, session: &str, request: &Value) {
        let found = locked(&self.0)
            .session_of(pass, session)
            .and_then(|session| session.running.remove(&request.to_string()));
        if let Some(running) = found {
            // The call may have finished in the meantime.
            let _ = running.stop.send(());
        }
    }

    pub(crate) fn views(&self) -> Vec<ClientView> {
        let now = Instant::now();
        let clock = unix_ms();
        let mut shown: Vec<_> = locked(&self.0)
            .sessions
            .values()
            .filter_map(|session| {
                let quiet = now.saturating_duration_since(session.seen);
                let busy = !session.running.is_empty();
                (busy || quiet <= SHOWN).then(|| {
                    let view = ClientView {
                        app: session.pass.grant.clone(),
                        client: session.caller.client.clone(),
                        version: session.caller.version.clone(),
                        busy,
                        last_seen_ms: clock.saturating_sub(whole_ms(quiet.as_millis())),
                    };
                    (quiet, view)
                })
            })
            .collect();
        shown.sort_by_key(|(quiet, _)| *quiet);
        shown.into_iter().map(|(_, view)| view).collect()
    }

    #[cfg(test)]
    fn age(&self, id: &str, by: Duration) {
        if let Some(session) = locked(&self.0).sessions.get_mut(id) {
            session.seen = session.seen.checked_sub(by).unwrap();
        }
    }
}

/// A registered call. Dropping it takes it off its session, however it ended.
pub(crate) struct RunningCall {
    sessions: Sessions,
    session: String,
    request: String,
    serial: u64,
    stopped: oneshot::Receiver<()>,
}

impl RunningCall {
    /// Waits until the call has to end.
    pub(crate) async fn stopped(&mut self) -> Stopped {
        match (&mut self.stopped).await {
            Ok(()) => Stopped::ByAgent,
            Err(_) => Stopped::Disconnected,
        }
    }
}

impl Drop for RunningCall {
    fn drop(&mut self) {
        let mut table = locked(&self.sessions.0);
        let Some(session) = table.sessions.get_mut(&self.session) else {
            return;
        };
        // A cancelled call's id may already belong to a newer one.
        if session
            .running
            .get(&self.request)
            .is_some_and(|running| running.serial == self.serial)
        {
            session.running.remove(&self.request);
        }
        session.seen = Instant::now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Token;
    use serde_json::json;

    fn grant(id: &str, name: Option<&str>) -> (Grant, Pass) {
        let hash = TokenHash::of(&Token::generate().unwrap());
        let grant = Grant {
            id: id.into(),
            name: name.map(Into::into),
            hash: hash.clone(),
        };
        let pass = Pass {
            grant: id.into(),
            hash,
        };
        (grant, pass)
    }

    fn table() -> (Sessions, Pass) {
        let sessions = Sessions::default();
        let (manual, pass) = grant("manual", None);
        sessions.allow(vec![manual]);
        (sessions, pass)
    }

    fn open(sessions: &Sessions, pass: &Pass, name: &str) -> String {
        sessions
            .open(pass, name.into(), None, "2025-11-25")
            .unwrap()
    }

    #[test]
    fn a_full_table_drops_the_quietest_idle_session() {
        let (sessions, pass) = table();
        let ids: Vec<_> = (0..MAX_SESSIONS)
            .map(|n| open(&sessions, &pass, &n.to_string()))
            .collect();
        sessions.age(&ids[0], Duration::from_secs(60));
        sessions.age(&ids[1], Duration::from_secs(30));
        let busy = sessions.register(&pass, &ids[0], &json!(1)).unwrap();
        open(&sessions, &pass, "new");
        assert!(sessions.see(&pass, &ids[0]).is_some());
        assert!(sessions.see(&pass, &ids[1]).is_none());
        drop(busy);
    }

    #[test]
    fn a_table_full_of_work_takes_no_one_new() {
        let (sessions, pass) = table();
        let _running: Vec<_> = (0..MAX_SESSIONS)
            .map(|n| {
                let id = open(&sessions, &pass, &n.to_string());
                sessions.register(&pass, &id, &json!(1)).unwrap()
            })
            .collect();
        let refused = sessions.open(&pass, "new".into(), None, "2025-11-25");
        assert_eq!(refused, Err(NotOpened::Full));
    }

    #[test]
    fn a_replaced_token_opens_no_session() {
        let (sessions, old) = table();
        open(&sessions, &old, "a");
        let (manual, new) = grant("manual", None);
        sessions.allow(vec![manual]);
        assert!(sessions.views().is_empty());
        let late = sessions.open(&old, "a".into(), None, "2025-11-25");
        assert_eq!(late, Err(NotOpened::Revoked));
        open(&sessions, &new, "a");
    }

    #[test]
    fn a_grant_sees_its_own_sessions_only() {
        let sessions = Sessions::default();
        let (one, first) = grant("codex", Some("Codex"));
        let (two, second) = grant("cursor", Some("Cursor"));
        sessions.allow(vec![one.clone(), two]);
        let id = open(&sessions, &first, "calls itself something else");
        let seen = sessions.see(&first, &id).unwrap().caller;
        assert_eq!(
            (seen.app.as_str(), seen.client.as_str()),
            ("codex", "Codex")
        );
        let _call = sessions.register(&first, &id, &json!(1)).unwrap();
        assert!(sessions.see(&second, &id).is_none());
        assert!(!sessions.close(&second, &id));
        assert_eq!(
            sessions.register(&second, &id, &json!(2)).err(),
            Some(NotRegistered::Gone)
        );
        sessions.cancel(&second, &id, &json!(1));
        assert!(sessions.views()[0].busy);
        // Taking one grant away leaves the other alone.
        let other = open(&sessions, &second, "x");
        sessions.allow(vec![one]);
        assert!(sessions.see(&first, &id).is_some());
        assert!(sessions.see(&second, &other).is_none());
        assert!(sessions.close(&first, &id));
    }

    #[test]
    fn use_is_written_down_until_the_grant_goes() {
        let sessions = Sessions::default();
        let tokens = [Token::generate().unwrap(), Token::generate().unwrap()];
        let grants: Vec<_> = tokens
            .iter()
            .zip(["a", "b"])
            .map(|(token, id)| Grant {
                id: id.into(),
                name: None,
                hash: TokenHash::of(token),
            })
            .collect();
        sessions.allow(grants.clone());
        assert!(sessions.last_used().is_empty());
        assert!(sessions.admit(b"zph_mcp_wrong").is_none());
        let pass = sessions.admit(tokens[1].expose().as_bytes()).unwrap();
        assert_eq!(pass.grant, "b");
        assert_eq!(sessions.last_used()[0].0, "b");
        sessions.allow(grants[..1].to_vec());
        assert!(sessions.last_used().is_empty());
        assert!(sessions.admit(tokens[1].expose().as_bytes()).is_none());
    }

    #[tokio::test]
    async fn cancelling_and_disconnecting_are_told_apart() {
        let (sessions, pass) = table();
        let id = open(&sessions, &pass, "a");
        let mut one = sessions.register(&pass, &id, &json!(1)).unwrap();
        let mut text = sessions.register(&pass, &id, &json!("1")).unwrap();
        assert_eq!(
            sessions.register(&pass, &id, &json!(1)).err(),
            Some(NotRegistered::SameId)
        );
        sessions.cancel(&pass, &id, &json!(1));
        assert_eq!(one.stopped().await, Stopped::ByAgent);
        // The id is free again, and the old call must not take the new one off.
        let _again = sessions.register(&pass, &id, &json!(1)).unwrap();
        drop(one);
        assert_eq!(
            sessions.register(&pass, &id, &json!(1)).err(),
            Some(NotRegistered::SameId)
        );
        sessions.close_all();
        assert_eq!(text.stopped().await, Stopped::Disconnected);
        assert_eq!(
            sessions.register(&pass, &id, &json!(2)).err(),
            Some(NotRegistered::Gone)
        );
    }

    #[test]
    fn quiet_clients_leave_the_list_unless_they_are_busy() {
        let (sessions, pass) = table();
        let old = open(&sessions, &pass, "old");
        let working = open(&sessions, &pass, "working");
        open(&sessions, &pass, "new");
        let call = sessions.register(&pass, &working, &json!(1)).unwrap();
        sessions.age(&old, SHOWN + Duration::from_secs(1));
        sessions.age(&working, SHOWN + Duration::from_secs(1));
        let names: Vec<_> = sessions
            .views()
            .into_iter()
            .map(|view| (view.client, view.busy))
            .collect();
        assert_eq!(names, [("new".into(), false), ("working".into(), true)]);
        drop(call);
        assert_eq!(sessions.views().len(), 2);
    }
}
