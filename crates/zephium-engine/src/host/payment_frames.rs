//! The frames of the companies that take payments. A checkout often keeps the
//! card's fields in frames of Stripe, Adyen and the like, which the page's own
//! script cannot reach.
//!
//! Such a frame is looked at only when the person has just acted on the page:
//! as they go into a field, choose a card, or send the form. Each time one
//! script runs there once and leaves nothing behind. WebView2 counts that
//! script as the person's click, which is why it never runs unasked, and web
//! messages stay off. Only frames whose committed address, as WebView2 tells
//! it, is a known company's are ever touched. A company may still keep its
//! fields out of reach: in a sandbox without scripts, or behind checks of its
//! own.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2, ICoreWebView2Frame, ICoreWebView2Frame2, ICoreWebView2Frame7, ICoreWebView2_4,
};
use webview2_com::{
    ExecuteScriptCompletedHandler, FrameChildFrameCreatedEventHandler,
    FrameContentLoadingEventHandler, FrameCreatedEventHandler, FrameDestroyedEventHandler,
    FrameNavigationStartingEventHandler,
};
use windows::core::{Interface as _, HSTRING, PWSTR};

/// Frames within frames that are followed: some companies wrap their fields.
const DEEPEST: u8 = 3;
/// Frames of one page that are followed; advertising alone can bring dozens.
const MOST: usize = 64;
/// Navigations one frame can have begun and not finished.
const MOST_NAVIGATIONS: usize = 8;

const SCRIPT: &str = include_str!("payment_frame_script.js");

struct Watched {
    key: u32,
    /// The frame of the page itself it stands in, itself where it is one.
    root: u32,
    /// The frame it stands in, for one that is not the page's own.
    parent: Option<u32>,
    depth: u8,
    frame: ICoreWebView2Frame2,
    /// The address the page gave it, which stays on its element when the
    /// frame goes on from there by itself.
    first: Option<String>,
    /// Where the frame's document came from, once it has begun to load.
    address: Option<String>,
    /// Where it is going, by the navigation taking it there: one that is
    /// overtaken must not lend its address to the document of another.
    next: Vec<(u64, String)>,
}

type Frames = RefCell<Vec<Watched>>;

/// The frames of one view, followed for as long as it lives.
#[derive(Default)]
pub(super) struct PaymentFrames(Rc<Frames>);

/// One frame that may be asked.
pub(super) struct PaymentFrame {
    frame: ICoreWebView2Frame2,
    /// The company's origin, which the script holds the document to: it may
    /// have become another since it was looked up.
    pub(super) origin: String,
    /// The addresses the page may know the frame by, or the one around it.
    standing: Vec<String>,
    /// Whether it stands in the page itself, not within another frame.
    pub(super) in_page: bool,
}

fn update(frames: &Weak<Frames>, key: u32, change: impl FnOnce(&mut Watched)) {
    if let Some(frames) = frames.upgrade() {
        if let Ok(mut frames) = frames.try_borrow_mut() {
            if let Some(watched) = frames.iter_mut().find(|watched| watched.key == key) {
                change(watched);
            }
        }
    }
}

fn follow(
    frames: &Weak<Frames>,
    frame: ICoreWebView2Frame,
    depth: u8,
    // The frame of the page it is somewhere within, and the one just around it.
    within: Option<(u32, u32)>,
) -> windows::core::Result<()> {
    thread_local!(static NEXT: Cell<u32> = const { Cell::new(0) });
    let Some(list) = frames.upgrade() else {
        return Ok(());
    };
    let key = NEXT.with(|next| next.replace(next.get().wrapping_add(1)));
    let root = within.map_or(key, |(root, _)| root);
    let parent = within.map(|(_, parent)| parent);
    let page = frame.cast::<ICoreWebView2Frame2>()?;
    {
        let Ok(mut list) = list.try_borrow_mut() else {
            return Ok(());
        };
        if list.len() >= MOST {
            return Ok(());
        }
        list.push(Watched {
            key,
            root,
            parent,
            depth,
            frame: page.clone(),
            first: None,
            address: None,
            next: Vec::new(),
        });
    }
    let mut token = 0;
    let (starting, loading, ended) = (frames.clone(), frames.clone(), frames.clone());
    // SAFETY: a live frame on its own thread. Each handler holds only a weak
    // reference to the list, so neither keeps the other alive.
    unsafe {
        page.add_NavigationStarting(
            &FrameNavigationStartingEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let mut address = PWSTR::null();
                    args.Uri(&mut address)?;
                    let address = webview2_com::take_pwstr(address);
                    let mut navigation = 0;
                    args.NavigationId(&mut navigation)?;
                    update(&starting, key, |watched| {
                        // A redirect is the same navigation, elsewhere.
                        watched.next.retain(|(id, _)| *id != navigation);
                        if watched.next.len() == MOST_NAVIGATIONS {
                            watched.next.remove(0);
                        }
                        watched.next.push((navigation, address));
                    });
                }
                Ok(())
            })),
            &mut token,
        )?;
        page.add_ContentLoading(
            &FrameContentLoadingEventHandler::create(Box::new(move |_, args| {
                // Until its own address is known the document has none.
                update(&loading, key, |watched| watched.address = None);
                let Some(args) = args else {
                    return Ok(());
                };
                let (mut failed, mut navigation) = (windows::core::BOOL(0), 0);
                args.IsErrorPage(&mut failed)?;
                args.NavigationId(&mut navigation)?;
                update(&loading, key, |watched| {
                    let at = watched.next.iter().position(|(id, _)| *id == navigation);
                    let next = at.map(|at| watched.next.remove(at).1);
                    watched.address = next.filter(|_| !failed.as_bool());
                    if watched.first.is_none() {
                        watched.first.clone_from(&watched.address);
                    }
                });
                Ok(())
            })),
            &mut token,
        )?;
        frame.add_Destroyed(
            &FrameDestroyedEventHandler::create(Box::new(move |_, _| {
                if let Some(frames) = ended.upgrade() {
                    if let Ok(mut frames) = frames.try_borrow_mut() {
                        frames.retain(|watched| watched.key != key);
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        if depth < DEEPEST {
            if let Ok(parent) = frame.cast::<ICoreWebView2Frame7>() {
                let frames = frames.clone();
                parent.add_FrameCreated(
                    &FrameChildFrameCreatedEventHandler::create(Box::new(
                        move |_, args| match args {
                            Some(args) => {
                                follow(&frames, args.Frame()?, depth + 1, Some((root, key)))
                            }
                            None => Ok(()),
                        },
                    )),
                    &mut token,
                )?;
            }
        }
    }
    Ok(())
}

impl PaymentFrames {
    /// Follows the frames `core` makes from here on.
    pub(super) fn attach(&self, core: &ICoreWebView2) {
        let frames = Rc::downgrade(&self.0);
        let mut token = 0;
        // SAFETY: a live view on its own thread; see `follow` for the handler.
        let attached = core.cast::<ICoreWebView2_4>().and_then(|core| unsafe {
            core.add_FrameCreated(
                &FrameCreatedEventHandler::create(Box::new(move |_, args| match args {
                    Some(args) => follow(&frames, args.Frame()?, 0, None),
                    None => Ok(()),
                })),
                &mut token,
            )
        });
        if attached.is_err() {
            eprintln!("autofill: payment frames cannot be followed in this view");
        }
    }

    /// The frames of known payment companies there are now. One within
    /// another's frame is left out: what is seen of it there, nobody but that
    /// frame can tell. Only a payment company's may hold one.
    pub(super) fn known(&self) -> Vec<PaymentFrame> {
        let Ok(frames) = self.0.try_borrow() else {
            return Vec::new();
        };
        frames
            .iter()
            .filter_map(|watched| {
                let address = watched.address.as_deref().filter(|at| takes_payments(at))?;
                let origin = url::Url::parse(address)
                    .ok()?
                    .origin()
                    .ascii_serialization();
                let mut holder = watched.parent;
                while let Some(key) = holder {
                    let frame = frames.iter().find(|frame| frame.key == key)?;
                    frame.address.as_deref().filter(|at| takes_payments(at))?;
                    holder = frame.parent;
                }
                let around = frames.iter().find(|frame| frame.key == watched.root)?;
                Some(PaymentFrame {
                    standing: around
                        .first
                        .iter()
                        .chain(&around.address)
                        .cloned()
                        .collect(),
                    frame: watched.frame.clone(),
                    origin,
                    in_page: watched.depth == 0,
                })
            })
            .collect()
    }
}

fn takes_payments(address: &str) -> bool {
    // The native probe's own pages stand in for a company's.
    #[cfg(test)]
    if address.starts_with("http://127.0.0.1:")
        && address
            .split('#')
            .next()
            .is_some_and(|at| at.ends_with("/pay"))
    {
        return true;
    }
    zephium_core::autofill::is_payment_company(address)
}

impl PaymentFrame {
    /// Whether it stands in one of the frames the page said can be seen.
    pub(super) fn is_among(&self, shown: &[String]) -> bool {
        self.standing.iter().any(|address| shown.contains(address))
    }

    /// Runs the script once for `op`. `done` hears its value as JSON, or
    /// nothing when it could not run; a frame that goes away drops it unheard.
    pub(super) fn run(&self, op: &str, card: &str, done: impl FnOnce(Option<String>) + 'static) {
        let script = zeroize::Zeroizing::new(format!(
            "{}({op:?},{card},{})",
            frame_script(),
            serde_json::Value::from(self.origin.as_str())
        ));
        let handler = ExecuteScriptCompletedHandler::create(Box::new(move |result, value| {
            let _scope = crate::platform::imp::CompletionScope::enter();
            done(result.is_ok().then_some(value));
            Ok(())
        }));
        // SAFETY: a frame of a live view on its own thread; one that is gone
        // answers with an error.
        let _ = unsafe {
            self.frame
                .ExecuteScript(&HSTRING::from(script.as_str()), &handler)
        };
    }
}

fn frame_script() -> String {
    SCRIPT.trim_end().replace(
        super::autofill::FIELD_TOOLS_MARK,
        super::autofill::FIELD_TOOLS,
    )
}
