//! Runs tool calls: how many at once, in what order, for how long, and what
//! is written down about them.
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::{timeout, timeout_at, Instant};

use crate::audit::{ActionOutcome, Audit};
use crate::grants::Pass;
use crate::session::{NotRegistered, RunningCall, Sessions, Stopped};
use crate::signin::Pairings;
use crate::tools::{
    Answer, BrowserTools, Caller, ToolCall, ToolFailure, WaitFor, EVALUATE, NETWORK,
};
use crate::{locked, Grant};

const MAX_RUNNING: usize = 8;
/// Few enough that calls waiting for the person never use up every slot.
const MAX_HAND_OFFS: usize = 2;
/// Calls that may line up for one tab, the running one included.
const MAX_LINE: usize = 8;
const CALL_LIMIT: Duration = Duration::from_secs(30);
const OWN_LIMIT_SLACK: Duration = Duration::from_secs(5);
/// Several pages take longer than one. With [`LINE_LIMIT`] it still ends
/// within the minute most agents allow.
const PAGES_LIMIT: Duration = Duration::from_secs(34);
/// The person confirms an upload meanwhile. It stays under a minute alone;
/// one that had to wait in line first is told "still waiting" a little late.
const UPLOAD_LIMIT: Duration = Duration::from_secs(50);
/// For everything a call waits for before it runs, so that together with
/// [`CALL_LIMIT`] it stays under the minute most agents allow.
const LINE_LIMIT: Duration = Duration::from_secs(20);
/// The line of calls that name no tab and go to the active one.
const ACTIVE_TAB: &str = "";

/// What every connection shares.
pub(crate) struct Shared {
    pub(crate) port: u16,
    pub(crate) sessions: Sessions,
    pub(crate) pairings: Pairings,
    pub(crate) audit: Mutex<Audit>,
    pub(crate) tools: Arc<dyn BrowserTools>,
    running: Arc<Semaphore>,
    hand_offs: Arc<Semaphore>,
    lines: Lines,
}

impl Shared {
    pub(crate) fn new(port: u16, grants: Vec<Grant>, tools: Arc<dyn BrowserTools>) -> Self {
        let sessions = Sessions::default();
        sessions.allow(grants);
        Self {
            port,
            sessions,
            pairings: Pairings::default(),
            audit: Mutex::default(),
            tools,
            running: Arc::new(Semaphore::new(MAX_RUNNING)),
            hand_offs: Arc::new(Semaphore::new(MAX_HAND_OFFS)),
            lines: Lines::default(),
        }
    }

    pub(crate) fn allow(&self, grants: Vec<Grant>) {
        self.sessions.allow(grants);
        self.tools.activity();
    }

    pub(crate) fn end_sessions(&self) {
        self.sessions.close_all();
        self.tools.activity();
    }

    pub(crate) fn register(
        &self,
        pass: &Pass,
        session: &str,
        request: &Value,
    ) -> Result<Registered, NotRegistered> {
        Ok(Registered {
            running: self.sessions.register(pass, session, request)?,
            _told: Told(self.tools.clone()),
        })
    }
}

/// A call that counts as running for its agent. The fields are dropped in
/// this order: whoever is told looks at the list of agents at once, and must
/// not find this one busy with a call that is over.
pub(crate) struct Registered {
    running: RunningCall,
    _told: Told,
}

/// Tells the browser when it is dropped.
struct Told(Arc<dyn BrowserTools>);

impl Drop for Told {
    fn drop(&mut self) {
        self.0.activity();
    }
}

/// How a call ended.
pub(crate) enum Ended {
    Answered(Result<Answer, ToolFailure>),
    /// The agent cancelled it and expects no answer.
    Cancelled,
}

/// Runs one call to its end. Dropping the future, as happens when the agent
/// hangs up, cancels the call.
pub(crate) async fn run(
    shared: &Arc<Shared>,
    caller: Caller,
    call: ToolCall,
    registered: &mut Registered,
) -> Ended {
    let mut action = Action::begin(shared, &call, &caller);
    tokio::select! {
        biased;
        stopped = registered.running.stopped() => match stopped {
            Stopped::ByAgent => Ended::Cancelled,
            Stopped::Disconnected => Ended::Answered(failure(
                "This agent was disconnected from Zephium. Do not retry unless the user asks.",
            )),
        },
        result = perform(shared, caller, call) => {
            action.finish(&result);
            Ended::Answered(result)
        }
    }
}

async fn perform(shared: &Shared, caller: Caller, call: ToolCall) -> Result<Answer, ToolFailure> {
    // The order matters: a call waiting for its tab must not take a slot
    // that calls on other tabs could use.
    let ready_by = Instant::now() + LINE_LIMIT;
    let _turn = match line_for(&call) {
        Some(tab) => Some(shared.lines.turn(tab, ready_by).await?),
        None => None,
    };
    let _hand_off = if matches!(
        call,
        ToolCall::RequestUserAction { .. }
            | ToolCall::PauseForHuman { .. }
            | ToolCall::UploadFile { .. }
            | ToolCall::FillPaymentCard { .. }
            | ToolCall::CheckEmailOtp { .. }
            | ToolCall::Click {
                confirm_action: true,
                ..
            }
            | ToolCall::Type {
                confirm_action: true,
                ..
            }
            | ToolCall::InputRich {
                confirm_action: true,
                ..
            }
    ) {
        Some(shared.hand_offs.clone().try_acquire_owned().map_err(|_| {
            sentence("The user is already being asked for something. Wait for that to finish.")
        })?)
    } else {
        None
    };
    let _slot = by(ready_by, shared.running.clone().acquire_owned())
        .await
        .ok_or_else(|| sentence("Too many calls are running. Try again in a moment."))?;
    // Asked last, so that turning it off also stops a call that was waiting.
    if call.name() == EVALUATE && !shared.tools.js_allowed() {
        return failure("Running JavaScript is off. The user can allow it in Zephium under Settings > Connections > Browser MCP server. Use the other browser tools instead.");
    }
    if call.name() == NETWORK && !shared.tools.devtools_allowed() {
        return failure("Looking at network requests is off. The user can allow it in Zephium under Settings > Connections > Browser MCP server.");
    }
    let name = call.name();
    let limit = limit_for(&call);
    match timeout(limit, shared.tools.call(caller, call)).await {
        Ok(result) => result,
        Err(_) => Err(ToolFailure(format!(
            "{name} did not finish within {} seconds and was stopped. Take a snapshot to see the page as it is now.",
            limit.as_secs()
        ))),
    }
}

fn sentence(text: &str) -> ToolFailure {
    ToolFailure(text.to_owned())
}

fn failure(text: &str) -> Result<Answer, ToolFailure> {
    Err(sentence(text))
}

/// A permit, unless it takes too long.
async fn by<E>(
    deadline: Instant,
    permit: impl Future<Output = Result<OwnedSemaphorePermit, E>>,
) -> Option<OwnedSemaphorePermit> {
    timeout_at(deadline, permit).await.ok()?.ok()
}

fn limit_for(call: &ToolCall) -> Duration {
    let own = match call {
        ToolCall::Wait {
            until: WaitFor::Ms(ms),
            ..
        } => *ms,
        ToolCall::Wait { timeout_ms, .. }
        | ToolCall::RequestUserAction { timeout_ms, .. }
        | ToolCall::WebFetch { timeout_ms, .. } => *timeout_ms,
        ToolCall::PauseForHuman { timeout_secs, .. } => timeout_secs.saturating_mul(1_000),
        ToolCall::ReadPages { .. } | ToolCall::MapsResearch { .. } => return PAGES_LIMIT,
        ToolCall::UploadFile { .. }
        | ToolCall::FillPaymentCard { .. }
        | ToolCall::CheckEmailOtp { .. }
        | ToolCall::Click {
            confirm_action: true,
            ..
        }
        | ToolCall::Type {
            confirm_action: true,
            ..
        }
        | ToolCall::InputRich {
            confirm_action: true,
            ..
        } => return UPLOAD_LIMIT,
        _ => return CALL_LIMIT,
    };
    Duration::from_millis(own).saturating_add(OWN_LIMIT_SLACK)
}

/// Which line a call stands in. Listing and opening tabs need none, a search
/// and pages to read have tabs to themselves, and whoever closes several tabs
/// waits for each in its turn. The answer to a dialog may be what the call
/// before it waits for.
fn line_for(call: &ToolCall) -> Option<&str> {
    match call {
        ToolCall::ListTabs
        | ToolCall::NewTab { .. }
        | ToolCall::CloseYours
        | ToolCall::Search { .. }
        | ToolCall::HandleDialog { .. }
        | ToolCall::ReadPages { .. }
        | ToolCall::WebFetch { .. }
        | ToolCall::ListPaymentCards => None,
        ToolCall::CloseTab { tabs } if tabs.len() > 1 => None,
        _ => Some(call.tab().unwrap_or(ACTIVE_TAB)),
    }
}

struct Line {
    turn: Arc<Semaphore>,
    /// How many calls stand in it or run. An empty line is removed.
    calls: usize,
}

/// One line of calls for each tab, so two calls never act on one page at once.
#[derive(Clone, Default)]
struct Lines(Arc<Mutex<HashMap<String, Line>>>);

impl Lines {
    async fn turn(&self, tab: &str, ready_by: Instant) -> Result<Turn, ToolFailure> {
        let (place, turn) = {
            let mut lines = locked(&self.0);
            let line = lines.entry(tab.to_owned()).or_insert_with(|| Line {
                turn: Arc::new(Semaphore::new(1)),
                calls: 0,
            });
            if line.calls >= MAX_LINE {
                return Err(sentence(
                    "Too many calls are waiting for this tab. Send them one after another.",
                ));
            }
            line.calls += 1;
            let place = Place {
                lines: self.clone(),
                tab: tab.to_owned(),
            };
            (place, line.turn.clone())
        };
        let permit = by(ready_by, turn.acquire_owned()).await.ok_or_else(|| {
            sentence("Another call is still working on this tab. Try again when it has finished.")
        })?;
        Ok(Turn {
            _permit: permit,
            _place: place,
        })
    }
}

/// The permit goes first, so the line never disappears while it is held.
struct Turn {
    _permit: OwnedSemaphorePermit,
    _place: Place,
}

struct Place {
    lines: Lines,
    tab: String,
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut lines = locked(&self.lines.0);
        if let Some(line) = lines.get_mut(&self.tab) {
            line.calls = line.calls.saturating_sub(1);
            if line.calls == 0 {
                lines.remove(&self.tab);
            }
        }
    }
}

/// The entry in the list of recent actions. Dropped before it is finished,
/// the call was cancelled. [`Registered`], which outlives it, tells the
/// browser that the entry changed.
struct Action {
    shared: Arc<Shared>,
    id: u64,
    finished: bool,
}

impl Action {
    fn begin(shared: &Arc<Shared>, call: &ToolCall, caller: &Caller) -> Self {
        let id = locked(&shared.audit).begin(call.name(), caller.client.clone());
        shared.tools.activity();
        Self {
            shared: shared.clone(),
            id,
            finished: false,
        }
    }

    fn finish(&mut self, result: &Result<Answer, ToolFailure>) {
        let (outcome, site) = match result {
            Ok(answer) => (ActionOutcome::Done, answer.site.clone()),
            Err(_) => (ActionOutcome::Refused, None),
        };
        self.finished = true;
        locked(&self.shared.audit).finish(self.id, outcome, site);
    }
}

impl Drop for Action {
    fn drop(&mut self) {
        if !self.finished {
            locked(&self.shared.audit).finish(self.id, ActionOutcome::Cancelled, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Token, TokenHash};

    fn wait(until: WaitFor, timeout_ms: u64) -> ToolCall {
        ToolCall::Wait {
            tab: None,
            until,
            timeout_ms,
        }
    }

    #[test]
    fn calls_with_their_own_wait_get_a_little_more() {
        assert_eq!(limit_for(&ToolCall::ListTabs), CALL_LIMIT);
        assert_eq!(
            limit_for(&wait(WaitFor::Load, 15_000)),
            Duration::from_secs(20)
        );
        assert_eq!(
            limit_for(&wait(WaitFor::Ms(1_000), 15_000)),
            Duration::from_secs(6)
        );
    }

    #[test]
    fn pages_to_read_end_within_a_minute_and_hold_up_no_tab() {
        let pages = ToolCall::ReadPages {
            urls: vec!["https://example.com/".into()],
            max_chars: 6_000,
        };
        assert!(LINE_LIMIT + limit_for(&pages) < Duration::from_secs(55));
        assert_eq!(line_for(&pages), None);
        let close = |tabs: &[&str]| ToolCall::CloseTab {
            tabs: tabs.iter().map(|tab| (*tab).to_owned()).collect(),
        };
        assert_eq!(line_for(&close(&["t1"])), Some("t1"));
        assert_eq!(line_for(&close(&["t1", "t2"])), None);
    }

    fn soon() -> Instant {
        Instant::now() + LINE_LIMIT
    }

    #[tokio::test(start_paused = true)]
    async fn a_line_is_bounded_in_length_and_in_time() {
        let lines = Lines::default();
        let first = lines.turn("t1", soon()).await.unwrap();
        // Another tab does not wait.
        drop(lines.turn("t2", soon()).await.unwrap());
        let waiting: Vec<_> = (1..MAX_LINE)
            .map(|_| {
                let lines = lines.clone();
                tokio::spawn(async move { lines.turn("t1", soon()).await.is_ok() })
            })
            .collect();
        tokio::task::yield_now().await;
        assert!(lines.turn("t1", soon()).await.is_err());
        // Paused time runs on to the limit, and all of them give up.
        for call in waiting {
            assert!(!call.await.unwrap());
        }
        drop(first);
        assert!(locked(&lines.0).is_empty());
    }

    /// Never finishes a call.
    struct Stuck;

    impl BrowserTools for Stuck {
        fn js_allowed(&self) -> bool {
            true
        }

        fn call(&self, _: Caller, _: ToolCall) -> crate::ToolFuture {
            Box::pin(std::future::pending())
        }

        fn activity(&self) {}
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_that_never_finishes_is_stopped() {
        let token = Token::generate().unwrap();
        let grant = Grant::manual(TokenHash::of(&token));
        let shared = Arc::new(Shared::new(1, vec![grant], Arc::new(Stuck)));
        let pass = shared.sessions.admit(token.expose().as_bytes()).unwrap();
        let session = shared
            .sessions
            .open(&pass, "a".into(), None, "2025-11-25")
            .unwrap();
        let caller = shared.sessions.see(&pass, &session).unwrap().caller;
        let hand_off = ToolCall::RequestUserAction {
            tab: None,
            message: "Sign in".into(),
            timeout_ms: 240_000,
        };
        for (call, seconds) in [
            (ToolCall::ListTabs, 30),
            (wait(WaitFor::Load, 1_000), 6),
            (hand_off, 245),
        ] {
            let id = serde_json::json!(1);
            let mut running = shared.register(&pass, &caller.session, &id).unwrap();
            let began = tokio::time::Instant::now();
            let ended = run(&shared, caller.clone(), call, &mut running).await;
            assert_eq!(began.elapsed().as_secs(), seconds);
            let Ended::Answered(Err(ToolFailure(sentence))) = ended else {
                panic!("it was stopped, not answered");
            };
            assert!(sentence.contains(&format!("{seconds} seconds")));
            assert_eq!(
                locked(&shared.audit).views()[0].outcome,
                ActionOutcome::Refused
            );
        }
        // Both waits together have one limit: the agent gives up in a minute.
        let turn = shared.lines.turn("t1", soon()).await.unwrap();
        let full = shared
            .running
            .clone()
            .acquire_many_owned(MAX_RUNNING as u32);
        let full = full.await.unwrap();
        tokio::spawn(async move {
            tokio::time::sleep(LINE_LIMIT / 2).await;
            drop(turn);
        });
        let id = serde_json::json!(1);
        let mut running = shared.register(&pass, &caller.session, &id).unwrap();
        let picture = ToolCall::Screenshot {
            tab: Some("t1".into()),
            target: None,
        };
        let began = Instant::now();
        run(&shared, caller.clone(), picture, &mut running).await;
        assert_eq!(began.elapsed().as_secs(), LINE_LIMIT.as_secs());
        drop(full);
        assert_eq!(shared.running.available_permits(), MAX_RUNNING);
        assert_eq!(shared.hand_offs.available_permits(), MAX_HAND_OFFS);
        assert!(locked(&shared.lines.0).is_empty());
    }
}
