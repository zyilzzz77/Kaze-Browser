//! Dialogs of the page's while an agent acts in it. They stay the browser's
//! own, in front of the person, who can always answer them. Beside that an
//! agent may answer one, but only one that its own act opened: a dialog that
//! comes while no act is under way is the person's.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use zephium_core::ids::ItemId;

use super::session::Session;
use super::Run;
use crate::page_agent::{shortened, Answer, PageAgentFailure, PageAgentOp, PageAgentReply};
use crate::platform::imp::{schedule_browser_timeout, ContentPolicyTimeout};

/// How long after an act the page is still listened to, so that a dialog
/// which comes late is at least known of.
const AFTER: Duration = Duration::from_secs(3);
/// How soon after an act began a dialog has to open to count as its doing.
const SOON: Duration = Duration::from_secs(3);
const MAX_MESSAGE: usize = 500;

#[derive(Clone)]
struct Opened {
    kind: String,
    message: String,
    /// What a `prompt` has in it already.
    preset: String,
    yours: bool,
}

impl Opened {
    fn refusal(&self) -> PageAgentFailure {
        PageAgentFailure::DialogOpen {
            kind: self.kind.clone(),
            message: self.message.clone(),
            yours: self.yours,
        }
    }
}

struct Watch {
    session: Rc<Session>,
    /// The act under way. A dialog is an agent's while this one is open.
    act: RefCell<Weak<Run>>,
    began: Cell<Instant>,
    opened: RefCell<Option<Opened>>,
    timer: RefCell<Option<ContentPolicyTimeout>>,
}

thread_local! {
    static WATCHES: RefCell<HashMap<ItemId, Rc<Watch>>> = RefCell::default();
}

fn watch_of(tab: ItemId) -> Option<Rc<Watch>> {
    WATCHES.with(|all| all.try_borrow().ok()?.get(&tab).cloned())
}

/// Stops listening to `tab`.
pub(super) fn forget(tab: ItemId) {
    let gone = WATCHES
        .try_with(|all| all.try_borrow_mut().ok()?.remove(&tab))
        .ok()
        .flatten();
    drop(gone);
}

/// Whether this request may open a dialog.
pub(super) fn may_open(op: &PageAgentOp) -> bool {
    matches!(
        op,
        PageAgentOp::Click { .. }
            | PageAgentOp::Type { .. }
            | PageAgentOp::Press { .. }
            | PageAgentOp::Select { .. }
            | PageAgentOp::Drag { .. }
            | PageAgentOp::SetFiles { .. }
            | PageAgentOp::Evaluate { .. }
    )
}

/// Answers a dialog, or refuses what cannot be done while one is open. Hands
/// the request back when nothing of the kind is in its way.
pub(super) fn first(tab: ItemId, op: PageAgentOp, answer: Answer) -> Option<(PageAgentOp, Answer)> {
    let watch = watch_of(tab);
    let opened = watch
        .as_ref()
        .and_then(|watch| watch.opened.try_borrow().ok()?.clone());
    let (accept, text) = match (op, &opened) {
        (PageAgentOp::Dialog { accept, text }, _) => (accept, text),
        // The record of requests is the browser's own and goes on.
        (op @ PageAgentOp::Network { .. }, _) | (op, None) => return Some((op, answer)),
        (_, Some(opened)) => {
            answer.give(Err(opened.refusal()));
            return None;
        }
    };
    let (Some(watch), Some(opened)) = (watch, opened) else {
        answer.give(Err(PageAgentFailure::NoDialog));
        return None;
    };
    if !opened.yours {
        answer.give(Err(opened.refusal()));
        return None;
    }
    let mut parameters = json!({ "accept": accept });
    if opened.kind == "prompt" {
        parameters["promptText"] = text.unwrap_or(opened.preset).into();
    }
    watch
        .session
        .call("Page.handleJavaScriptDialog", parameters, move |done| {
            answer.give(match done {
                Some(_) => Ok(PageAgentReply::Value(json!({ "answered": true }))),
                // The person was faster.
                None => Err(PageAgentFailure::NoDialog),
            });
        });
    None
}

/// Listens to the page's dialogs from now on, then goes on with the act. An
/// act goes on without when the page cannot be listened to.
pub(super) fn listen(run: &Rc<Run>, then: impl FnOnce(&Rc<Run>) + 'static) {
    if let Some(watch) = watch_of(run.tab) {
        watch.act.replace(Rc::downgrade(run));
        watch.began.set(Instant::now());
        keep(&watch, run.tab);
        return then(run);
    }
    let run = run.clone();
    let core = run.core.clone();
    Session::open(&core, move |session| {
        if !run.still() {
            return;
        }
        let Some(session) = session else {
            return then(&run);
        };
        let watch = Rc::new(Watch {
            session: session.clone(),
            act: RefCell::new(Rc::downgrade(&run)),
            began: Cell::new(Instant::now()),
            opened: RefCell::default(),
            timer: RefCell::default(),
        });
        let (opening, closed) = (Rc::downgrade(&watch), Rc::downgrade(&watch));
        let heard = session.hear("Page.javascriptDialogOpening", move |event| {
            if let Some(watch) = opening.upgrade() {
                watch.open(event);
            }
        }) && session.hear("Page.javascriptDialogClosed", move |_| {
            if let Some(watch) = closed.upgrade() {
                watch.opened.replace(None);
            }
        });
        if !heard {
            return then(&run);
        }
        WATCHES.with(|all| {
            if let Ok(mut all) = all.try_borrow_mut() {
                all.insert(run.tab, watch.clone());
            }
        });
        keep(&watch, run.tab);
        session.call("Page.enable", json!({}), move |_| {
            if run.still() {
                then(&run);
            }
        });
    });
}

impl Watch {
    fn open(&self, event: &Value) {
        let text = |key: &str, most: usize| {
            let text = event.get(key).and_then(Value::as_str);
            shortened(text.unwrap_or_default(), most)
        };
        let act = self.act.borrow().upgrade().filter(|run| run.open());
        // A script of the agent's can go on for long, and what the person
        // does in the page meanwhile is not its doing.
        let yours = act.is_some() && self.began.get().elapsed() < SOON;
        let opened = Opened {
            kind: text("type", 20),
            message: text("message", MAX_MESSAGE),
            preset: text("defaultPrompt", MAX_MESSAGE),
            yours,
        };
        let site = url::Url::parse(&text("url", 4_000)).ok();
        let site = site.as_ref().and_then(|url| url.host_str());
        let told = json!({ "kind": opened.kind, "message": opened.message, "site": site });
        let refusal = opened.refusal();
        self.opened.replace(Some(opened));
        // The page stands still until the dialog is answered, and so would
        // the act.
        if let Some(run) = act {
            if yours {
                run.value(json!({ "dialog": told, "navigating": false }));
            } else {
                run.fail(refusal);
            }
        }
    }
}

/// Looks in on `watch` until its act is over and no dialog is open.
fn keep(watch: &Rc<Watch>, tab: ItemId) {
    let later = Rc::downgrade(watch);
    let timer = schedule_browser_timeout(AFTER, move || {
        let Some(watch) = later.upgrade() else {
            return;
        };
        let acting = watch.act.borrow().upgrade().is_some_and(|run| run.open());
        if acting || watch.opened.borrow().is_some() {
            keep(&watch, tab);
        } else if watch_of(tab).is_some_and(|now| Rc::ptr_eq(&now, &watch)) {
            forget(tab);
        }
    });
    let none = timer.is_none();
    drop(watch.timer.replace(timer));
    if none {
        forget(tab);
    }
}
