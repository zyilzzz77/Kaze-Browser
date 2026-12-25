//! The record of a page's requests, kept in a session of its own from when an
//! agent starts it until it is stopped, runs out, or the page leaves its site.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};
use zephium_core::ids::ItemId;

use super::session::Session;
use super::Run;
use crate::page_agent::network::{BodyAt, NetworkLog, NETWORK_EVENTS};
use crate::page_agent::{veil, AgentNetwork, PageAgentFailure, PageAgentReply};
use crate::platform::imp::{schedule_browser_timeout, ContentPolicyTimeout};

const LONGEST: Duration = Duration::from_secs(10 * 60);
/// How long a record that has ended can still be read.
const KEPT: Duration = Duration::from_secs(10 * 60);
/// The most tabs recorded at once.
const MAX_RECORDS: usize = 4;

struct Record {
    log: RefCell<NetworkLog>,
    /// None once it has ended.
    session: RefCell<Option<Rc<Session>>>,
    timer: RefCell<Option<ContentPolicyTimeout>>,
}

thread_local! {
    static RECORDS: RefCell<HashMap<ItemId, Rc<Record>>> = RefCell::default();
}

fn record_of(tab: ItemId) -> Option<Rc<Record>> {
    RECORDS.with(|all| all.try_borrow().ok()?.get(&tab).cloned())
}

/// Ends the record of `tab` and drops all there is of it.
pub(super) fn forget(tab: ItemId) {
    let gone = RECORDS
        .try_with(|all| all.try_borrow_mut().ok()?.remove(&tab))
        .ok()
        .flatten();
    if let Some(gone) = gone {
        gone.end();
    }
}

impl Record {
    /// Stops listening. What the browser had turned on for it goes off with
    /// the session, whose last holder may be the event that ends it.
    fn end(&self) {
        drop(self.timer.take());
        if let Some(session) = self.session.take() {
            session.call("Network.disable", json!({}), |_| {});
        }
    }

    fn recording(&self) -> bool {
        self.session.borrow().is_some()
    }
}

/// Runs out in `after`: first the listening, then the record itself.
fn limit(record: &Rc<Record>, tab: ItemId, after: Duration) {
    let later = Rc::downgrade(record);
    let timer = schedule_browser_timeout(after, move || {
        let Some(record) = later.upgrade() else {
            return;
        };
        if record.recording() {
            record.end();
            limit(&record, tab, KEPT);
        } else if record_of(tab).is_some_and(|now| Rc::ptr_eq(&now, &record)) {
            forget(tab);
        }
    });
    let none = timer.is_none();
    drop(record.timer.replace(timer));
    if none {
        forget(tab);
    }
}

pub(super) fn network(run: &Rc<Run>, action: AgentNetwork) -> Result<(), PageAgentFailure> {
    let missing = || {
        PageAgentFailure::Script("Nothing is recorded for this tab. Start a record first.".into())
    };
    match action {
        AgentNetwork::Start => return start(run),
        AgentNetwork::Stop => {
            forget(run.tab);
            run.value(json!({ "recording": false }));
        }
        AgentNetwork::List { limit, only_failed } => {
            let record = record_of(run.tab).ok_or_else(missing)?;
            let mut told = record.log.borrow().list(limit, only_failed);
            told["recording"] = record.recording().into();
            run.value(told);
        }
        AgentNetwork::Detail { id } => {
            let record = record_of(run.tab).ok_or_else(missing)?;
            let detail = record.log.borrow().detail(id);
            let Some((told, body)) = detail else {
                return Err(PageAgentFailure::NotFound);
            };
            tell(run, &record, told, body);
        }
    }
    Ok(())
}

fn start(run: &Rc<Run>) -> Result<(), PageAgentFailure> {
    forget(run.tab);
    let full = RECORDS.with(|all| {
        all.try_borrow()
            .map_or(true, |all| all.len() >= MAX_RECORDS)
    });
    if full {
        return Err(PageAgentFailure::Script(
            "Too many tabs are recorded at once. Stop another record first.".into(),
        ));
    }
    let own = run.clone();
    Session::open(&run.core, move |session| {
        let page = match (own.standing)() {
            Ok(page) if own.open() => page,
            Ok(_) => return,
            Err(failure) => return own.fail(failure),
        };
        let log = session
            .as_ref()
            .and_then(|session| NetworkLog::new(&page, session.frame().to_owned()));
        let (Some(session), Some(log)) = (session, log) else {
            return own.fail(PageAgentFailure::Unavailable);
        };
        let site = log.site().to_owned();
        let record = Rc::new(Record {
            log: RefCell::new(log),
            session: RefCell::new(Some(session.clone())),
            timer: RefCell::default(),
        });
        let tab = own.tab;
        let heard = NETWORK_EVENTS.into_iter().all(|event| {
            let later = Rc::downgrade(&record);
            session.hear(event, move |body| {
                let Some(record) = later.upgrade().filter(|record| record.recording()) else {
                    return;
                };
                let stays = record
                    .log
                    .try_borrow_mut()
                    .map_or(true, |mut log| log.note(event, body));
                if !stays {
                    record.end();
                    limit(&record, tab, KEPT);
                }
            })
        });
        if !heard {
            return own.fail(PageAgentFailure::Unavailable);
        }
        // Told of navigations, so that the record ends where the site does.
        session.call("Page.enable", json!({}), |_| {});
        let enable = json!({
            "maxTotalBufferSize": 10_000_000, "maxResourceBufferSize": 1_000_000,
            "maxPostDataSize": 64 * 1024,
        });
        session.call("Network.enable", enable, move |enabled| {
            if !own.still() {
                return;
            }
            if enabled.is_none() {
                return own.fail(PageAgentFailure::Unavailable);
            }
            RECORDS.with(|all| {
                if let Ok(mut all) = all.try_borrow_mut() {
                    all.insert(tab, record.clone());
                }
            });
            limit(&record, tab, LONGEST);
            own.value(json!({ "recording": true, "site": site }));
        });
    });
    Ok(())
}

/// Answers with `told`, and with the body when the browser still has it.
fn tell(run: &Rc<Run>, record: &Rc<Record>, mut told: Value, body: BodyAt) {
    let session = record.session.borrow().clone();
    let (request, mime, session) = match (body, session) {
        (BodyAt::None(why), _) => {
            told["body_note"] = why.into();
            return run.value(told);
        }
        (_, None) => {
            told["body_note"] = "The record has ended, and bodies went with it.".into();
            return run.value(told);
        }
        (BodyAt::Request(request, mime), Some(session)) => (request, mime, session),
    };
    let run = run.clone();
    let wanted = json!({ "requestId": request });
    session.call("Network.getResponseBody", wanted, move |answer| {
        if !run.still() {
            return;
        }
        let encoded =
            answer.as_ref().and_then(|told| told.get("base64Encoded")) == Some(&true.into());
        let body = answer.and_then(|mut answer| answer.get_mut("body").map(Value::take));
        let Some(Value::String(body)) = body else {
            told["body_note"] = "The browser no longer has the body.".into();
            return run.value(told);
        };
        let Some(answer) = run.close() else {
            return;
        };
        // A long body takes longer to go through than the interface can wait.
        // A thread that cannot start drops the answer, given as unavailable.
        let _ = std::thread::Builder::new()
            .name("page-agent-body".into())
            .spawn(move || {
                let body = if encoded {
                    let bytes = base64::engine::general_purpose::STANDARD.decode(body);
                    String::from_utf8_lossy(&bytes.unwrap_or_default()).into_owned()
                } else {
                    body
                };
                let (body, cut) = veil::body(&body, &mime);
                told["response_body"] = body.into();
                told["response_body_truncated"] = cut.into();
                answer.give(Ok(PageAgentReply::Value(told)));
            });
    });
}
