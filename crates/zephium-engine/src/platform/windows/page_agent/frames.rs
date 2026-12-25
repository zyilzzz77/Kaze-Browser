//! The text of frames of other sites, which the page's own script cannot
//! reach: each is asked in a world of its own, through a session that lasts
//! as long as the reading.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use serde_json::{json, Value};

use super::session::Session;
use super::{Run, NEXT_REF, WORLD};
use crate::page_agent::{self, reading::FrameText};
use crate::platform::imp::{schedule_browser_timeout, ContentPolicyTimeout};

const MAX_FRAMES: usize = 6;
const MAX_TEXT: usize = 20_000;
/// A frame that does not answer by then is left out.
const PATIENCE: Duration = Duration::from_secs(3);

type Then = Box<dyn FnOnce(&Rc<Run>, Vec<FrameText>)>;

struct Gathering {
    run: Rc<Run>,
    /// Ends with the reading, and the frames' own sessions with it.
    session: RefCell<Option<Rc<Session>>>,
    asked: Cell<usize>,
    waiting: Cell<usize>,
    texts: RefCell<Vec<(usize, FrameText)>>,
    then: RefCell<Option<Then>>,
    timer: RefCell<Option<ContentPolicyTimeout>>,
}

/// Reads the frames, then goes on with what they say, which may be nothing.
pub(super) fn read(run: &Rc<Run>, then: impl FnOnce(&Rc<Run>, Vec<FrameText>) + 'static) {
    let gathering = Rc::new(Gathering {
        run: run.clone(),
        session: RefCell::default(),
        asked: Cell::new(0),
        // One for the frames in the page's own process, one for the others.
        waiting: Cell::new(2),
        texts: RefCell::default(),
        then: RefCell::new(Some(Box::new(then))),
        timer: RefCell::default(),
    });
    let late = Rc::downgrade(&gathering);
    let timer = schedule_browser_timeout(PATIENCE, move || {
        if let Some(gathering) = late.upgrade() {
            gathering.finish();
        }
    });
    gathering.timer.replace(timer);
    Session::open(&run.core, move |session| {
        let Some(session) = session.filter(|_| gathering.run.still()) else {
            return gathering.finish();
        };
        gathering.session.replace(Some(session.clone()));
        let own = gathering.clone();
        let within = session.clone();
        session.call("Page.getFrameTree", json!({}), move |tree| {
            let mut found = Vec::new();
            if let Some(tree) = tree.as_ref().and_then(|tree| tree.get("frameTree")) {
                strangers(tree, 0, &mut found);
            }
            for (frame, url) in found {
                own.ask(&within, &frame, &url);
            }
            own.settled();
        });
        let (heard, parent) = (Rc::downgrade(&gathering), Rc::downgrade(&session));
        session.hear("Target.attachedToTarget", move |event| {
            let text = |path: &str| event.pointer(path).and_then(Value::as_str);
            if let (Some(gathering), Some(parent), Some(id), Some(frame), Some(url)) = (
                heard.upgrade(),
                parent.upgrade(),
                text("/sessionId"),
                text("/targetInfo/targetId"),
                text("/targetInfo/url"),
            ) {
                gathering.ask(&parent.within(id), frame, url);
            }
        });
        let attach = json!({
            "autoAttach": true, "waitForDebuggerOnStart": false, "flatten": true,
            "filter": [{ "type": "iframe", "exclude": false }, { "exclude": true }],
        });
        // The frames there are have been told of by the time this is answered.
        session.call("Target.setAutoAttach", attach, move |_| gathering.settled());
    });
}

/// The frames of `tree` that the page around them cannot look into. What is
/// in one of those is left to its own script.
fn strangers(tree: &Value, depth: usize, found: &mut Vec<(String, String)>) {
    if depth > 8 {
        return;
    }
    let text = |node: &Value, key: &str| {
        let text = node
            .pointer(&format!("/frame/{key}"))
            .and_then(Value::as_str);
        text.map(ToOwned::to_owned)
    };
    let origin = text(tree, "securityOrigin");
    let children = tree.get("childFrames").and_then(Value::as_array);
    for child in children.into_iter().flatten().take(100) {
        if text(child, "securityOrigin") == origin {
            strangers(child, depth + 1, found);
        } else if let (Some(id), Some(url)) = (text(child, "id"), text(child, "url")) {
            found.push((id, url));
        }
    }
}

impl Gathering {
    fn ask(self: &Rc<Self>, session: &Rc<Session>, frame: &str, url: &str) {
        let host = page_agent::told_url(url)
            .and_then(|url| url::Url::parse(&url).ok())
            .and_then(|url| {
                let host = url.host_str()?;
                Some(match url.port() {
                    Some(port) => format!("{host}:{port}"),
                    None => host.to_owned(),
                })
            });
        let (Some(host), true) = (host, self.asked.get() < MAX_FRAMES) else {
            return;
        };
        if self.then.borrow().is_none() || !self.run.still() {
            return;
        }
        let place = self.asked.get();
        self.asked.set(place + 1);
        self.waiting.set(self.waiting.get() + 1);
        let world = json!({ "frameId": frame, "worldName": WORLD });
        let (own, next) = (self.clone(), session.clone());
        session.call("Page.createIsolatedWorld", world, move |world| {
            let context = world
                .as_ref()
                .and_then(|world| world.get("executionContextId"))
                .and_then(Value::as_i64);
            let Some(context) = context.filter(|_| own.run.still()) else {
                return own.settled();
            };
            let wanted = json!({
                "selector": null, "maxChars": MAX_TEXT, "article": false, "quiet": true,
                "framed": true,
            });
            let script = json!({
                "expression": page_agent::tool(NEXT_REF.get(), "text", &wanted),
                "contextId": context, "userGesture": false, "awaitPromise": true,
                "returnByValue": true,
            });
            next.call("Runtime.evaluate", script, move |told| {
                let text = told
                    .as_ref()
                    .and_then(|told| told.pointer("/result/value/text"))
                    .and_then(Value::as_str)
                    .filter(|text| !text.trim().is_empty());
                if let (Some(text), Ok(mut texts)) = (text, own.texts.try_borrow_mut()) {
                    let text = text.to_owned();
                    texts.push((place, FrameText { host, text }));
                }
                own.settled();
            });
        });
    }

    fn settled(&self) {
        self.waiting.set(self.waiting.get().saturating_sub(1));
        if self.waiting.get() == 0 {
            self.finish();
        }
    }

    fn finish(&self) {
        drop(self.timer.take());
        let then = self.then.take();
        drop(self.session.take());
        let mut texts = self.texts.take();
        texts.sort_by_key(|text| text.0);
        if let Some(then) = then.filter(|_| self.run.still()) {
            then(&self.run, texts.into_iter().map(|text| text.1).collect());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_frames_the_page_cannot_look_into_are_asked_for() {
        let frame = |id: &str, origin: &str, within: Vec<Value>| {
            json!({
                "frame": { "id": id, "securityOrigin": origin, "url": format!("{origin}/{id}") },
                "childFrames": within,
            })
        };
        let (own, other) = ("https://a.test", "https://b.a.test");
        let deep = frame("deep", other, Vec::new());
        let tree = frame(
            "top",
            own,
            vec![
                frame("same", own, vec![deep]),
                frame("other", other, vec![frame("its", other, Vec::new())]),
            ],
        );
        let mut found = Vec::new();
        strangers(&tree, 0, &mut found);
        let ids: Vec<_> = found.iter().map(|one| one.0.as_str()).collect();
        assert_eq!(ids, ["deep", "other"]);
        strangers(&json!({}), 0, &mut found);
        assert_eq!(found.len(), 2);
    }
}
