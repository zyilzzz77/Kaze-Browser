//! Opt-in check of translation against a real WebView2 controller: a page with
//! the strictest policy is read, written and put back, sees nothing of it and
//! gains no click by it; a document that is gone is not touched.
use super::media_grabber_qualification::serve;
use super::qualification::{until, Host};
use crate::host::translate::{read_reply, source, TranslateOp, TranslateReply, WORLD};
use crate::platform::imp::{evaluate_isolated, evaluate_passively, IsolatedScript};
use serde_json::json;
use std::rc::Rc;
use std::sync::mpsc;
use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE};
use wry::{WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

const PAGE: &str = r#"<!doctype html><html lang="en"><meta http-equiv="content-security-policy"
content="default-src 'none'; script-src 'none'; require-trusted-types-for 'script'; trusted-types 'none'">
<title>t</title><body><main><p>Hello <b>world</b></p><pre>code</pre>
<div contenteditable="true">typed <i>nested</i></div><input value="secret"></main>"#;

/// The answer to `op`; none when nothing came of it.
fn ask(view: &WebView, op: TranslateOp, current: bool) -> Option<TranslateReply> {
    let (tx, rx) = mpsc::channel();
    evaluate_isolated(
        &view.webview(),
        IsolatedScript {
            world: WORLD,
            source: source(&op).unwrap(),
            gesture: false,
        },
        Rc::new(move || current),
        move |value| {
            let _ = tx.send(value.and_then(|value| read_reply(&op, &value)));
        },
    );
    let mut answer = None;
    until(
        || {
            answer = rx.try_recv().ok();
            answer.is_some()
        },
        10,
    );
    answer.flatten()
}

/// What the page itself would find, asked without a click of anyone's.
fn page(view: &WebView, script: &str) -> String {
    let (tx, rx) = mpsc::channel();
    assert!(evaluate_passively(&view.webview(), script, move |value| {
        let _ = tx.send(value);
    }));
    let mut answer = None;
    until(
        || {
            answer = rx.try_recv().ok();
            answer.is_some()
        },
        10,
    );
    answer.flatten().unwrap()
}

#[test]
#[ignore = "requires an interactive Windows desktop and installed WebView2"]
fn native_windows_translate_probe() {
    unsafe {
        windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        )
        .ok()
        .unwrap();
    }
    let root = std::env::temp_dir().join(format!("zephium-translate-probe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let site = root.join("site");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(site.join("page.html"), PAGE).unwrap();
    let window = Host::new();
    let _ = unsafe { ShowWindow(window.0, SW_SHOWNOACTIVATE) };
    let mut context = wry::WebContext::new(Some(root.join("profile")));
    let view = WebViewBuilder::new_with_web_context(&mut context)
        .with_html("<p>first</p>")
        .with_visible(true)
        .with_focused(false)
        .with_additional_browser_args(crate::network::browser_arguments())
        .build(&window)
        .unwrap();
    serve(&view, "strict.example", &site);
    view.load_url("https://strict.example/page.html").unwrap();
    until(
        || {
            page(
                &view,
                "document.title==='t'&&document.readyState==='complete'",
            ) == "true"
        },
        10,
    );
    let html = page(&view, "document.body.innerHTML");

    let Some(TranslateReply::Probed(sample)) = ask(&view, TranslateOp::Probe, true) else {
        panic!("the page was not read");
    };
    assert_eq!(sample.lang.as_deref(), Some("en"));
    assert!(sample.text.contains("Hello") && !sample.text.contains("typed"));

    let collect = |current| {
        ask(
            &view,
            TranslateOp::Collect {
                restart: true,
                items: 50,
                chars: 1000,
            },
            current,
        )
    };
    let Some(TranslateReply::Collected { items, more }) = collect(true) else {
        panic!("nothing was collected");
    };
    let read: Vec<_> = items.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!((read, more), (vec!["Hello ", "world"], false));
    let upper = items
        .iter()
        .map(|(id, text)| (*id, format!("{}<b>", text.to_uppercase())))
        .collect::<Vec<_>>();
    let write = |current| {
        ask(
            &view,
            TranslateOp::Apply {
                items: upper.clone(),
                rtl: false,
            },
            current,
        )
    };
    assert!(
        write(false).is_none(),
        "a document that is gone was written"
    );
    assert_eq!(page(&view, "document.body.innerHTML"), html);
    assert!(matches!(write(true), Some(TranslateReply::Applied(2))));
    assert_eq!(
        page(&view, "document.querySelector('p').textContent"),
        json!("HELLO <b>WORLD<b>").to_string()
    );
    assert_eq!(
        page(&view, "typeof globalThis.zephiumTranslate"),
        "\"undefined\""
    );
    assert!(ask(&view, TranslateOp::Show { translated: false }, true).is_some());
    assert_eq!(page(&view, "document.body.innerHTML"), html);
    assert_eq!(
        page(&view, "navigator.userActivation.hasBeenActive"),
        "false",
        "the page was handed a click"
    );

    // Closing in the middle of a step is safe. WebView2 may never answer then,
    // which is why desktop gives every step a time limit of its own.
    let (tx, rx) = mpsc::channel();
    evaluate_isolated(
        &view.webview(),
        IsolatedScript {
            world: WORLD,
            source: source(&TranslateOp::Probe).unwrap(),
            gesture: false,
        },
        Rc::new(|| true),
        move |value| {
            let _ = tx.send(value.is_some());
        },
    );
    drop(view);
    let closed = std::time::Instant::now();
    until(|| closed.elapsed().as_millis() > 500, 5);
    assert_ne!(rx.try_recv(), Ok(true), "a closed page answered");
    let _ = std::fs::remove_dir_all(&root);
}
