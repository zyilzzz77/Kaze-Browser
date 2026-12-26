//! Page text for translation: read from a page, written back in place, and
//! shown again as it was. The scripts run in an isolated world as nobody's
//! click, only in a visible view, and leave nothing behind that watches the
//! page. What a page answers is data: it is checked here and never logged.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use zephium_core::ids::{ItemId, ProfileId};

/// The document an operation is meant for. `document` is its navigation
/// epoch, which no other document of this process shares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TranslatePage {
    pub tab: ItemId,
    pub storage_profile: ProfileId,
    pub document: u64,
}

/// What to do in the page.
pub enum TranslateOp {
    /// Read a little text and what the page says of its language.
    Probe,
    /// Read the next texts, nearest to what is in view first. `restart` looks
    /// the page over again.
    Collect {
        restart: bool,
        items: u32,
        chars: u32,
    },
    /// Write translations in place of the texts read. `rtl` is the direction
    /// they are written in.
    Apply {
        items: Vec<(u32, String)>,
        rtl: bool,
    },
    /// Show what was translated, or the page's own text.
    Show { translated: bool },
}

pub enum TranslateReply {
    Probed(PageSample),
    Collected {
        items: Vec<(u32, String)>,
        more: bool,
    },
    Applied(u32),
    Shown,
}

/// What a page is like before anything is translated.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct PageSample {
    pub lang: Option<String>,
    /// The page asks browsers not to offer a translation.
    pub opted_out: bool,
    pub text: String,
}

impl std::fmt::Debug for PageSample {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PageSample")
            .field("opted_out", &self.opted_out)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TranslateRefusal {
    /// That document is no longer there.
    Gone,
    /// The page may be about to leave; ask again shortly.
    Moving,
    /// The tab is out of sight, where no script runs.
    Hidden,
    /// The script did not run, or its answer cannot be used.
    Script,
    /// This build or platform cannot do it.
    Unavailable,
}

pub type TranslateDone = Box<dyn FnOnce(Result<TranslateReply, TranslateRefusal>) + Send>;

/// Where something stands in the window's chrome, in its own pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TranslateRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Something that happened to a page, or that the person asked of it.
pub struct TranslateObserved {
    pub tab: ItemId,
    pub storage_profile: ProfileId,
    pub private: bool,
    pub document: u64,
    pub host: Option<String>,
    pub signal: TranslateSignal,
}

pub enum TranslateSignal {
    /// A visible page of a regular Space has loaded.
    Loaded,
    /// The document is gone.
    Left,
    /// A tab refused as hidden is in sight again.
    Shown,
    PageAsked,
    OriginalAsked,
    SelectionAsked {
        text: String,
        rect: TranslateRect,
    },
}

impl std::fmt::Debug for TranslateObserved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.signal {
            TranslateSignal::Loaded => "Loaded",
            TranslateSignal::Left => "Left",
            TranslateSignal::Shown => "Shown",
            TranslateSignal::PageAsked => "PageAsked",
            TranslateSignal::OriginalAsked => "OriginalAsked",
            TranslateSignal::SelectionAsked { .. } => "SelectionAsked",
        })
    }
}

pub type TranslateObserver = Arc<dyn Fn(TranslateObserved) + Send + Sync>;

/// What the page menu calls each choice, in the interface's language. An
/// empty name is not offered. `selection` holds `{text}`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TranslateMenu {
    pub page: String,
    pub original: String,
    pub selection: String,
}

static OFFER: AtomicBool = AtomicBool::new(false);

fn observer_slot() -> &'static RwLock<Option<TranslateObserver>> {
    static OBSERVER: OnceLock<RwLock<Option<TranslateObserver>>> = OnceLock::new();
    OBSERVER.get_or_init(|| RwLock::new(None))
}

fn menu_slot() -> &'static RwLock<TranslateMenu> {
    static MENU: OnceLock<RwLock<TranslateMenu>> = OnceLock::new();
    MENU.get_or_init(|| RwLock::new(TranslateMenu::default()))
}

/// Hears of pages on the UI thread, so it must not wait for anything.
pub fn set_translate_observer(observer: TranslateObserver) {
    *observer_slot().write().unwrap_or_else(|p| p.into_inner()) = Some(observer);
}

/// Whether loaded pages are told of at all.
pub fn set_translate_offer(on: bool) {
    OFFER.store(on, Ordering::Release);
}

pub fn set_translate_menu(menu: TranslateMenu) {
    *menu_slot().write().unwrap_or_else(|p| p.into_inner()) = menu;
}

/// The most of a page's text one answer may hold.
#[cfg(any(target_os = "windows", test))]
const LONGEST: usize = 8000;
/// The world the scripts share within one document.
#[cfg(target_os = "windows")]
pub(super) const WORLD: &str = "zephium-translate";
/// The longest selection worth a menu item.
#[cfg(any(target_os = "windows", test))]
const LONGEST_SELECTION: usize = 5000;
#[cfg(any(target_os = "windows", test))]
const PREVIEW: usize = 24;

/// The start of a selection for its menu item, on one line. An ampersand
/// would underline the letter after it.
#[cfg(any(target_os = "windows", test))]
fn preview(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut short: String = line.chars().take(PREVIEW).collect();
    if line.chars().count() > PREVIEW {
        short.truncate(short.trim_end().len());
        short.push('…');
    }
    short.replace('&', "&&")
}

/// What a page said to an operation, if it is an answer to it at all.
#[cfg(any(target_os = "windows", test))]
pub(super) fn read_reply(op: &TranslateOp, value: &serde_json::Value) -> Option<TranslateReply> {
    match op {
        TranslateOp::Probe => {
            let lang = value.get("lang")?.as_str()?.trim();
            let text = value.get("text")?.as_str()?;
            Some(TranslateReply::Probed(PageSample {
                lang: (!lang.is_empty() && lang.len() <= 256).then(|| lang.to_owned()),
                opted_out: value.get("optedOut")?.as_bool()?,
                text: text.chars().take(1200).collect(),
            }))
        }
        TranslateOp::Collect { items: most, .. } => {
            let rows = value.get("items")?.as_array()?;
            if rows.len() > *most as usize {
                return None;
            }
            let mut last = 0;
            let mut items = Vec::with_capacity(rows.len());
            for row in rows {
                let id = u32::try_from(row.get(0)?.as_u64()?).ok()?;
                let text = row.get(1)?.as_str()?;
                // Ids only ever grow, so none can come twice.
                if id <= last || text.chars().count() > LONGEST {
                    return None;
                }
                last = id;
                items.push((id, text.to_owned()));
            }
            Some(TranslateReply::Collected {
                items,
                more: value.get("more")?.as_bool()?,
            })
        }
        TranslateOp::Apply { items, .. } => {
            let wrote = u32::try_from(value.as_u64()?).ok()?;
            (wrote as usize <= items.len()).then_some(TranslateReply::Applied(wrote))
        }
        TranslateOp::Show { .. } => (value.as_bool()?).then_some(TranslateReply::Shown),
    }
}

#[cfg(any(target_os = "windows", test))]
pub(super) fn source(op: &TranslateOp) -> Option<String> {
    let (name, arg) = match op {
        TranslateOp::Probe => ("probe", serde_json::json!({})),
        TranslateOp::Collect {
            restart,
            items,
            chars,
        } => (
            "collect",
            serde_json::json!({ "restart": restart, "items": items, "chars": chars }),
        ),
        TranslateOp::Apply { items, rtl } => {
            ("apply", serde_json::json!({ "items": items, "rtl": rtl }))
        }
        TranslateOp::Show { translated } => {
            ("show", serde_json::json!({ "translated": translated }))
        }
    };
    let arg = serde_json::to_string(&arg).ok()?;
    Some(format!(
        "({}\n)(\"{name}\", {arg})",
        include_str!("translate_script.js")
    ))
}

#[cfg(target_os = "windows")]
pub(super) use windows_host::{offer_in_menu, TranslateSlot};

#[cfg(target_os = "windows")]
mod windows_host {
    use std::cell::Cell;
    use std::rc::Rc;

    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2ContextMenuRequestedEventArgs, ICoreWebView2Controller,
        COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND, COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_PAGE,
    };
    use windows::core::{BOOL, PWSTR};
    use windows::Win32::Foundation::{HWND, POINT};
    use wry::WebViewExtWindows;
    use zephium_core::ports::engine::Partition;

    use super::super::EngineHost;
    use super::*;
    use crate::navigation_epoch::NavigationEpochTracker;
    use crate::platform::imp::{evaluate_isolated, scale_of, IsolatedScript};

    const SELECTION: &str =
        "(() => { const s = getSelection(); if (!s || !s.rangeCount) return null; \
        const r = s.getRangeAt(0).getBoundingClientRect(); \
        return { x: r.x, y: r.y, width: r.width, height: r.height }; })()";

    /// What one view remembers of its document.
    #[derive(Clone, Default)]
    pub(in crate::host) struct TranslateSlot(Rc<Marks>);

    #[derive(Default)]
    struct Marks {
        /// The document the observer was last told of.
        document: Cell<Option<u64>>,
        /// A document that loaded out of sight.
        waiting: Cell<Option<u64>>,
        /// An operation was refused because the tab was hidden.
        paused: Cell<bool>,
        /// The page shows a translation.
        showing: Cell<bool>,
    }

    fn emit(observed: TranslateObserved) {
        let observer = observer_slot()
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(observer) = observer {
            observer(observed);
        }
    }

    impl EngineHost {
        fn tell_translate(&self, id: ItemId, document: u64, signal: TranslateSignal) {
            let (Some(view), Some(partition)) = (self.views.get(&id), self.partitions.get(&id))
            else {
                return;
            };
            let host = view
                .navigation
                .committed_snapshot()
                .filter(|(epoch, _)| epoch.raw() == document)
                .and_then(|(_, url)| url::Url::parse(&url).ok()?.host_str().map(str::to_owned));
            emit(TranslateObserved {
                tab: id,
                storage_profile: partition.profile(),
                private: matches!(partition, Partition::Ephemeral(_)),
                document,
                host,
                signal,
            });
        }

        /// The web document page `id` shows, if it is one that can be
        /// translated.
        fn translatable(&self, id: ItemId) -> Option<u64> {
            let view = self.views.get(&id)?;
            let (epoch, url) = view.navigation.committed_snapshot()?;
            (web(&url) && !view.navigation.document_replaced(epoch) && !self.floats(id))
                .then(|| epoch.raw())
        }

        pub(in crate::host) fn translate_loaded(&self, id: ItemId) {
            if !OFFER.load(Ordering::Acquire)
                || !self
                    .partitions
                    .get(&id)
                    .is_some_and(|partition| !matches!(partition, Partition::Ephemeral(_)))
            {
                return;
            }
            let (Some(document), Some(view)) = (self.translatable(id), self.views.get(&id)) else {
                return;
            };
            if self.hidden.contains(&id) {
                return view.translate.0.waiting.set(Some(document));
            }
            view.translate.0.waiting.set(None);
            view.translate.0.document.set(Some(document));
            self.tell_translate(id, document, TranslateSignal::Loaded);
        }

        /// The view shows another document than the one last told of, or is
        /// about to close.
        pub(in crate::host) fn translate_left(&self, id: ItemId) {
            let Some(view) = self.views.get(&id) else {
                return;
            };
            let marks = &view.translate.0;
            marks.waiting.set(None);
            marks.paused.set(false);
            marks.showing.set(false);
            if let Some(document) = marks.document.take() {
                self.tell_translate(id, document, TranslateSignal::Left);
            }
        }

        pub(in crate::host) fn translate_shown(&self, id: ItemId) {
            let Some(marks) = self.views.get(&id).map(|view| view.translate.clone()) else {
                return;
            };
            if marks.0.waiting.get().is_some() {
                marks.0.waiting.set(None);
                self.translate_loaded(id);
            }
            if marks.0.paused.replace(false) {
                if let Some(document) = marks.0.document.get() {
                    self.tell_translate(id, document, TranslateSignal::Shown);
                }
            }
        }

        pub(crate) fn perform_translate(
            &self,
            page: TranslatePage,
            op: TranslateOp,
            done: TranslateDone,
        ) {
            let ours = self
                .partitions
                .get(&page.tab)
                .is_some_and(|partition| partition.profile() == page.storage_profile);
            let Some(view) = self.views.get(&page.tab).filter(|_| ours) else {
                return done(Err(TranslateRefusal::Gone));
            };
            let navigation = view.navigation.clone();
            let Some(epoch) = navigation.current_committed() else {
                return done(Err(TranslateRefusal::Moving));
            };
            if epoch.raw() != page.document || navigation.document_replaced(epoch) {
                return done(Err(TranslateRefusal::Gone));
            }
            let marks = view.translate.clone();
            if self.hidden.contains(&page.tab) {
                marks.0.paused.set(true);
                if matches!(op, TranslateOp::Probe) {
                    marks.0.waiting.set(Some(page.document));
                }
                return done(Err(TranslateRefusal::Hidden));
            }
            let Some(source) = source(&op) else {
                return done(Err(TranslateRefusal::Script));
            };
            let permit = view.event_permit.clone();
            let still = navigation.clone();
            let current: Rc<dyn Fn() -> bool> = Rc::new(move || {
                permit.active_token().is_some() && still.current_committed() == Some(epoch)
            });
            let held = current.clone();
            evaluate_isolated(
                &view.view.webview(),
                IsolatedScript {
                    world: WORLD,
                    source,
                    gesture: false,
                },
                current,
                move |value| {
                    let reply = value.as_ref().and_then(|value| read_reply(&op, value));
                    let answer = match reply {
                        Some(reply) => {
                            match (&op, &reply) {
                                (_, TranslateReply::Applied(wrote)) if *wrote > 0 => {
                                    marks.0.showing.set(true);
                                }
                                (TranslateOp::Show { translated }, _) => {
                                    marks.0.showing.set(*translated);
                                }
                                _ => {}
                            }
                            Ok(reply)
                        }
                        None if held() => Err(TranslateRefusal::Script),
                        // Asking again tells whether it left or only might.
                        None => Err(TranslateRefusal::Moving),
                    };
                    done(answer);
                },
            );
        }

        /// A page menu's choice about the whole page.
        fn translate_asked(&self, id: ItemId, document: u64, original: bool) {
            if self.translatable(id) != Some(document) {
                return;
            }
            if let Some(view) = self.views.get(&id) {
                view.translate.0.document.set(Some(document));
            }
            let signal = if original {
                TranslateSignal::OriginalAsked
            } else {
                TranslateSignal::PageAsked
            };
            self.tell_translate(id, document, signal);
        }

        /// A page menu's choice about what is selected. Its place is asked of
        /// the page; one it cannot tell, as in a frame, is where the menu was.
        fn translate_selection_asked(
            &self,
            id: ItemId,
            document: u64,
            text: String,
            clicked: POINT,
        ) {
            if self.translatable(id) != Some(document) {
                return;
            }
            let Some(view) = self.views.get(&id) else {
                return;
            };
            let (origin, scale) = place_of(&view.view.controller());
            let zoom = view.applied_zoom.get();
            let menu = TranslateRect {
                x: origin.0 + f64::from(clicked.x) / scale,
                y: origin.1 + f64::from(clicked.y) / scale,
                width: 1.0,
                height: 1.0,
            };
            let permit = view.event_permit.clone();
            let navigation = view.navigation.clone();
            evaluate_isolated(
                &view.view.webview(),
                IsolatedScript {
                    world: WORLD,
                    source: SELECTION.into(),
                    gesture: false,
                },
                Rc::new(move || {
                    permit.active_token().is_some()
                        && navigation
                            .current_committed()
                            .is_some_and(|epoch| epoch.raw() == document)
                }),
                move |value| {
                    let rect = value
                        .as_ref()
                        .and_then(|value| rect_of(value, origin, zoom))
                        .unwrap_or(menu);
                    let _ = crate::host::try_with(move |host| {
                        if host.translatable(id) == Some(document) {
                            let signal = TranslateSignal::SelectionAsked { text, rect };
                            host.tell_translate(id, document, signal);
                        }
                    });
                },
            );
        }
    }

    fn web(url: &str) -> bool {
        url.starts_with("https://") || url.starts_with("http://")
    }

    /// Where the page view starts in the window's chrome, and how many screen
    /// pixels one of the chrome's is. Read from the native window, so a split
    /// is where it really is.
    fn place_of(controller: &ICoreWebView2Controller) -> ((f64, f64), f64) {
        use windows::Win32::Graphics::Gdi::MapWindowPoints;
        use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, GA_ROOT};
        let mut view = HWND::default();
        let mut corner = [POINT::default()];
        // SAFETY: plain reads of the live controller's own window.
        let scale = unsafe {
            if controller.ParentWindow(&mut view).is_err() {
                return ((0.0, 0.0), 1.0);
            }
            let window = GetAncestor(view, GA_ROOT);
            MapWindowPoints(Some(view), Some(window), &mut corner);
            scale_of(window)
        };
        let [corner] = corner;
        (
            (f64::from(corner.x) / scale, f64::from(corner.y) / scale),
            scale,
        )
    }

    fn rect_of(value: &serde_json::Value, origin: (f64, f64), zoom: f64) -> Option<TranslateRect> {
        let side = |key: &str| {
            value
                .get(key)
                .and_then(serde_json::Value::as_f64)
                .filter(|side| side.is_finite())
        };
        let (x, y, width, height) = (side("x")?, side("y")?, side("width")?, side("height")?);
        (width >= 1.0 && height >= 1.0).then_some(TranslateRect {
            x: origin.0 + x * zoom,
            y: origin.1 + y * zoom,
            width: width * zoom,
            height: height * zoom,
        })
    }

    /// A native string of at most `LONGEST_SELECTION` characters.
    fn bounded(text: PWSTR) -> Option<String> {
        use windows::Win32::System::Com::CoTaskMemFree;
        if text.is_null() {
            return None;
        }
        // A character takes at most two units.
        // SAFETY: a terminated string this call owns, read up to its end and
        // freed once.
        unsafe {
            let read = (0..=LONGEST_SELECTION * 2)
                .find(|offset| *text.0.add(*offset) == 0)
                .map(|length| String::from_utf16_lossy(std::slice::from_raw_parts(text.0, length)));
            CoTaskMemFree(Some(text.0.cast()));
            read.filter(|read| read.chars().count() <= LONGEST_SELECTION)
        }
    }

    /// Adds "Translate" for the page or for what is selected in it.
    pub(in crate::host) fn offer_in_menu(
        controller: &ICoreWebView2Controller,
        args: &ICoreWebView2ContextMenuRequestedEventArgs,
        id: ItemId,
        navigation: &NavigationEpochTracker,
    ) -> windows::core::Result<()> {
        use super::super::{dispatch::ask, peek::add_to_menu, try_with};

        let Some((epoch, url)) = navigation.committed_snapshot() else {
            return Ok(());
        };
        if !web(&url) {
            return Ok(());
        }
        let document = epoch.raw();
        let labels = menu_slot()
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let (mut selected, mut editable) = (BOOL::default(), BOOL::default());
        let mut kind = COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND::default();
        let mut at = POINT::default();
        // SAFETY: live arguments of this callback.
        let target = unsafe {
            let target = args.ContextMenuTarget()?;
            target.HasSelection(&mut selected)?;
            target.IsEditable(&mut editable)?;
            target.Kind(&mut kind)?;
            args.Location(&mut at)?;
            target
        };
        if editable.as_bool() {
            return Ok(());
        }
        if selected.as_bool() {
            let mut text = PWSTR::null();
            // SAFETY: as above; `bounded` frees the string.
            unsafe { target.SelectionText(&mut text) }?;
            let text = bounded(text).filter(|text| text.chars().any(char::is_alphabetic));
            let Some(text) = text.filter(|_| !labels.selection.is_empty()) else {
                return Ok(());
            };
            let label = labels.selection.replace("{text}", &preview(&text));
            return add_to_menu(controller, args, &label, Some(0), move || {
                let _ =
                    try_with(move |host| host.translate_selection_asked(id, document, text, at));
            });
        }
        if kind != COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_PAGE {
            return Ok(());
        }
        let original = ask(|host| {
            host.views
                .get(&id)
                .is_some_and(|view| view.translate.0.showing.get())
        })
        .unwrap_or(false);
        let label = if original {
            labels.original
        } else {
            labels.page
        };
        if label.is_empty() {
            return Ok(());
        }
        add_to_menu(controller, args, &label, None, move || {
            let _ = try_with(move |host| host.translate_asked(id, document, original));
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_selections_box_lands_in_the_chrome() {
            let value = serde_json::json!({ "x": 10, "y": 20, "width": 30, "height": 8 });
            assert_eq!(
                rect_of(&value, (100.0, 50.0), 1.5),
                Some(TranslateRect {
                    x: 115.0,
                    y: 80.0,
                    width: 45.0,
                    height: 12.0
                })
            );
            for value in [
                serde_json::json!(null),
                serde_json::json!({ "x": 0, "y": 0, "width": 0, "height": 0 }),
                serde_json::json!({ "x": "1", "y": 0, "width": 9, "height": 9 }),
            ] {
                assert_eq!(rect_of(&value, (0.0, 0.0), 1.0), None);
            }
        }
    }
}

/// Other platforms have no page text to give yet.
#[cfg(not(target_os = "windows"))]
impl super::EngineHost {
    pub(super) fn translate_loaded(&self, _id: ItemId) {}

    pub(super) fn translate_left(&self, _id: ItemId) {}
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const COLLECT: TranslateOp = TranslateOp::Collect {
        restart: true,
        items: 2,
        chars: 100,
    };

    fn collected(value: serde_json::Value) -> Option<(Vec<(u32, String)>, bool)> {
        match read_reply(&COLLECT, &value)? {
            TranslateReply::Collected { items, more } => Some((items, more)),
            _ => None,
        }
    }

    #[test]
    fn collected_texts_are_bounded_and_named_once() {
        assert_eq!(
            collected(json!({ "items": [[1, "a"], [4, "b"]], "more": true })),
            Some((vec![(1, "a".into()), (4, "b".into())], true))
        );
        assert_eq!(
            collected(json!({ "items": [], "more": false })),
            Some((vec![], false))
        );
        for value in [
            json!(null),
            json!({ "items": [[1, "a"]] }),
            json!({ "items": [[1, "a"], [1, "b"]], "more": false }),
            json!({ "items": [[2, "a"], [1, "b"]], "more": false }),
            json!({ "items": [[0, "a"]], "more": false }),
            json!({ "items": [[-1, "a"]], "more": false }),
            json!({ "items": [[1, 5]], "more": false }),
            json!({ "items": [[1, "a"], [2, "b"], [3, "c"]], "more": false }),
            json!({ "items": [[1, "x".repeat(LONGEST + 1)]], "more": false }),
        ] {
            assert!(collected(value).is_none());
        }
    }

    #[test]
    fn a_sample_is_cut_and_its_language_may_be_missing() {
        let read = |value| match read_reply(&TranslateOp::Probe, &value) {
            Some(TranslateReply::Probed(sample)) => Some(sample),
            _ => None,
        };
        let sample =
            read(json!({ "lang": " id ", "optedOut": false, "text": "ü".repeat(2000) })).unwrap();
        assert_eq!(sample.lang.as_deref(), Some("id"));
        assert_eq!(sample.text.chars().count(), 1200);
        assert!(!format!("{sample:?}").contains('ü'));
        let sample = read(json!({ "lang": "", "optedOut": true, "text": "" })).unwrap();
        assert_eq!((sample.lang, sample.opted_out), (None, true));
        assert!(read(json!({ "lang": "id", "text": "a" })).is_none());
    }

    #[test]
    fn a_page_cannot_claim_more_was_written_than_was_sent() {
        let apply = TranslateOp::Apply {
            items: vec![(1, "a".into())],
            rtl: false,
        };
        assert!(matches!(
            read_reply(&apply, &json!(1)),
            Some(TranslateReply::Applied(1))
        ));
        assert!(read_reply(&apply, &json!(2)).is_none());
        assert!(read_reply(&apply, &json!("1")).is_none());
        let show = TranslateOp::Show { translated: true };
        assert!(read_reply(&show, &json!(true)).is_some());
        assert!(read_reply(&show, &json!(null)).is_none());
    }

    #[test]
    fn text_enters_the_script_only_as_a_json_string() {
        let hostile = "\"); alert(1); (\"</script>\u{2028}";
        let source = source(&TranslateOp::Apply {
            items: vec![(3, hostile.into())],
            rtl: true,
        })
        .unwrap();
        let arg = source
            .rsplit_once(")(\"apply\", ")
            .and_then(|(_, rest)| rest.strip_suffix(')'))
            .unwrap();
        let arg: serde_json::Value = serde_json::from_str(arg).unwrap();
        assert_eq!(arg, json!({ "items": [[3, hostile]], "rtl": true }));
    }

    #[test]
    fn a_menu_item_previews_the_selection_on_one_line() {
        assert_eq!(preview(" Tom\n &  Jerry "), "Tom && Jerry");
        assert_eq!(preview(&"ab ".repeat(20)), "ab ab ab ab ab ab ab ab…");
        assert_eq!(preview("日本語"), "日本語");
    }

    #[test]
    fn a_signal_prints_as_its_name_only() {
        let observed = TranslateObserved {
            tab: ItemId::generate(),
            storage_profile: ProfileId::from(1),
            private: true,
            document: 1,
            host: Some("private.example".into()),
            signal: TranslateSignal::SelectionAsked {
                text: "secret".into(),
                rect: TranslateRect::default(),
            },
        };
        assert_eq!(format!("{observed:?}"), "SelectionAsked");
    }
}
