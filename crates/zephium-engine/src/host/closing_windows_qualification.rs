//! Opt-in check against real WebView2 controllers: a page that is closed for
//! what its own script answered must not take the browser down with it.
use super::qualification::{until, Host};
use crate::platform::imp::{evaluate_passively, in_completion, next_turn};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE};
use wry::{WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

#[test]
#[ignore = "requires an interactive Windows desktop and installed WebView2"]
fn native_windows_close_after_answer_probe() {
    unsafe {
        windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        )
        .ok()
        .unwrap();
    }
    let root = std::env::temp_dir().join(format!("zephium-closing-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let window = Host::new();
    let _ = unsafe { ShowWindow(window.0, SW_SHOWNOACTIVATE) };
    let mut context = wry::WebContext::new(Some(root.clone()));
    // Keeps the browser process, as other tabs do.
    let build = |context: &mut wry::WebContext| {
        WebViewBuilder::new_with_web_context(context)
            .with_html("<p>page")
            .with_visible(true)
            .with_additional_browser_args(crate::network::browser_arguments())
            .build(&window)
            .unwrap()
    };
    let kept = build(&mut context);
    for _ in 0..12 {
        let view = Rc::new(RefCell::new(Some(build(&mut context))));
        let core = view.borrow().as_ref().unwrap().webview();
        let closed = Rc::new(Cell::new(false));
        // Other requests are waiting too, as on a page in use.
        for _ in 0..4 {
            assert!(evaluate_passively(&core, "1", |_| {}));
        }
        let (closing, done) = (view.clone(), closed.clone());
        assert!(evaluate_passively(&core, "1", move |_| {
            assert!(in_completion());
            assert!(next_turn(move || {
                assert!(!in_completion());
                drop(closing.borrow_mut().take());
                done.set(true);
            }));
        }));
        for _ in 0..4 {
            assert!(evaluate_passively(&core, "1", |_| {}));
        }
        drop(core);
        until(|| closed.get(), 10);
        // Whatever was still on its way arrives now.
        let settled = std::time::Instant::now() + std::time::Duration::from_millis(60);
        until(|| std::time::Instant::now() > settled, 5);
    }
    let alive = Rc::new(Cell::new(false));
    let answered = alive.clone();
    assert!(evaluate_passively(&kept.webview(), "1", move |value| {
        answered.set(value.as_deref() == Some("1"));
    }));
    until(|| alive.get(), 10);
    drop(kept);
    drop(context);
    let _ = std::fs::remove_dir_all(&root);
}
