//! A DevTools session of an agent's own. What is turned on in it is off again
//! with it, and what the browser's other parts use is never touched: the Ask
//! panel's reader turns the runtime domain on and off in the view's main
//! session.

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::{json, Value};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2, ICoreWebView2DevToolsProtocolEventReceivedEventArgs2,
    ICoreWebView2DevToolsProtocolEventReceiver, ICoreWebView2_11,
};
use webview2_com::{
    CallDevToolsProtocolMethodCompletedHandler, DevToolsProtocolEventReceivedEventHandler,
};
use windows::core::{Interface as _, HSTRING, PWSTR};

use crate::platform::imp::page_script::call;
use crate::platform::imp::{take_pwstr_bounded, CompletionScope};

const MAX_EVENT_BYTES: usize = 256 * 1024;

pub(super) struct Session {
    core: ICoreWebView2,
    own: ICoreWebView2_11,
    id: String,
    /// The page this session was opened on; none for a session within it,
    /// which ends with it.
    page: Option<String>,
    hearing: RefCell<Vec<(ICoreWebView2DevToolsProtocolEventReceiver, i64)>>,
}

impl Session {
    /// Opens a session on the view's page. `done` hears once, `None` when it
    /// could not be had, unless the view goes away first.
    pub(super) fn open(core: &ICoreWebView2, done: impl FnOnce(Option<Rc<Self>>) + 'static) {
        let Ok(own) = core.cast::<ICoreWebView2_11>() else {
            return done(None);
        };
        // Answered here when a request cannot even be sent.
        let done = Rc::new(RefCell::new(Some(done)));
        let refuse = {
            let done = done.clone();
            move || {
                if let Some(done) = done.try_borrow_mut().ok().and_then(|mut done| done.take()) {
                    done(None);
                }
            }
        };
        let (next, refused) = (core.clone(), refuse.clone());
        let sent = call(core, "Target.getTargetInfo", json!({}), move |target| {
            let target = target
                .as_ref()
                .and_then(|target| target.pointer("/targetInfo/targetId"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            let Some(target) = target else {
                return refused();
            };
            let attach = json!({ "targetId": target, "flatten": true });
            let held = next.clone();
            // Heard even when nobody waits any more, so that a session is
            // never left behind.
            let sent = call(&next, "Target.attachToTarget", attach, move |response| {
                let session = response
                    .as_ref()
                    .and_then(|response| response.get("sessionId"))
                    .and_then(Value::as_str)
                    .map(|id| {
                        Rc::new(Self {
                            core: held,
                            own,
                            id: id.to_owned(),
                            page: Some(target),
                            hearing: RefCell::default(),
                        })
                    });
                let done = done.try_borrow_mut().ok().and_then(|mut done| done.take());
                if let Some(done) = done {
                    done(session);
                }
            });
            if !sent {
                refused();
            }
        });
        if !sent {
            refuse();
        }
    }

    /// The session `id`, which this one was told of.
    pub(super) fn within(&self, id: &str) -> Rc<Self> {
        Rc::new(Self {
            core: self.core.clone(),
            own: self.own.clone(),
            id: id.to_owned(),
            page: None,
            hearing: RefCell::default(),
        })
    }

    /// The page's own frame, whose name is that of its target.
    pub(super) fn frame(&self) -> &str {
        self.page.as_deref().unwrap_or_default()
    }

    /// Sends one command; `done` hears `None` when it was refused, and
    /// nothing when it could not be sent.
    pub(super) fn call(
        &self,
        method: &str,
        parameters: Value,
        done: impl FnOnce(Option<Value>) + 'static,
    ) {
        let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
            move |status, response| {
                let _scope = CompletionScope::enter();
                let told = status.is_ok().then(|| serde_json::from_str(&response).ok());
                done(told.flatten());
                Ok(())
            },
        ));
        // SAFETY: a live view's core on its own thread; the strings outlive
        // the call. A refused request drops the handler, and with it `done`.
        let _ = unsafe {
            self.own.CallDevToolsProtocolMethodForSession(
                &HSTRING::from(self.id.as_str()),
                &HSTRING::from(method),
                &HSTRING::from(parameters.to_string()),
                &handler,
            )
        };
    }

    /// Hands on each `event` of this session.
    pub(super) fn hear(&self, event: &str, heard: impl Fn(&Value) + 'static) -> bool {
        let session = self.id.clone();
        let handler =
            DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
                let _scope = CompletionScope::enter();
                let Some(args) = args else {
                    return Ok(());
                };
                let own = args.cast::<ICoreWebView2DevToolsProtocolEventReceivedEventArgs2>()?;
                let (mut from, mut body) = (PWSTR::null(), PWSTR::null());
                // SAFETY: live arguments; each string is freed once by the
                // bounded helper that takes it.
                let from = unsafe {
                    own.SessionId(&mut from)?;
                    take_pwstr_bounded(from, 256, 256)
                };
                if from.as_deref() != Some(session.as_str()) {
                    return Ok(());
                }
                // SAFETY: as above.
                let body = unsafe {
                    own.ParameterObjectAsJson(&mut body)?;
                    take_pwstr_bounded(body, MAX_EVENT_BYTES, MAX_EVENT_BYTES)
                };
                if let Some(body) = body.and_then(|body| serde_json::from_str(&body).ok()) {
                    heard(&body);
                }
                Ok(())
            }));
        let mut token = 0;
        // SAFETY: a live view's core on its own thread; the handler owns what
        // it uses and is taken off when the session is dropped.
        let receiver = unsafe {
            self.core
                .GetDevToolsProtocolEventReceiver(&HSTRING::from(event))
                .and_then(|receiver| {
                    receiver.add_DevToolsProtocolEventReceived(&handler, &mut token)?;
                    Ok(receiver)
                })
        };
        match (receiver, self.hearing.try_borrow_mut()) {
            (Ok(receiver), Ok(mut hearing)) => {
                hearing.push((receiver, token));
                true
            }
            _ => false,
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        for (receiver, token) in self.hearing.get_mut().drain(..) {
            // SAFETY: takes off this session's own registration on the view's
            // thread.
            let _ = unsafe { receiver.remove_DevToolsProtocolEventReceived(token) };
        }
        if self.page.is_some() {
            let _ = call(
                &self.core,
                "Target.detachFromTarget",
                json!({ "sessionId": self.id }),
                |_| {},
            );
        }
    }
}
