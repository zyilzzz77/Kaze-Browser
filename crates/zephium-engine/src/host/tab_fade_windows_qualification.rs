//! Opt-in check of a tab switch as the screen shows it, against real WebView2
//! controllers: the page comes up under its veil from the very first frame and
//! only ever clears, nothing but that page is veiled, and the veil takes
//! neither the pointer nor the keyboard.
use super::qualification::{until, Host};
use crate::platform::imp::{
    evaluate_passively, page_still_standing, tab_fade, IndicatorCut, PageStill, Stage,
};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{ClientToScreen, GetDC, GetPixel, ReleaseDC};
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetClientRect, GetForegroundWindow, IsWindowVisible, SetWindowPos, ShowWindow,
    WindowFromPoint, GA_ROOT, HWND_BOTTOM, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SW_SHOWNOACTIVATE,
};
use wry::{WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};
use zephium_core::geometry::Rect;
use zephium_core::ids::ItemId;
use zephium_core::ports::engine::StageMotion;
use zephium_core::split::{Axis, Pane};

type Rgb = (i32, i32, i32);
const RED: Rgb = (255, 0, 0);
const LIME: Rgb = (0, 255, 0);
const BLUE: Rgb = (0, 0, 255);

fn near(seen: Rgb, meant: Rgb) -> bool {
    (seen.0 - meant.0).abs() <= 12
        && (seen.1 - meant.1).abs() <= 12
        && (seen.2 - meant.2).abs() <= 12
}

fn wait(milliseconds: u64) {
    let settled = Instant::now() + Duration::from_millis(milliseconds);
    until(|| Instant::now() > settled, 5);
}

fn container(view: &WebView) -> HWND {
    let mut container = HWND::default();
    unsafe { view.controller().ParentWindow(&mut container) }.unwrap();
    container
}

#[test]
#[ignore = "requires an interactive Windows desktop and installed WebView2"]
fn native_windows_tab_fade_probe() {
    unsafe {
        windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        )
        .ok()
        .unwrap();
    }
    assert!(tab_fade::allowed(), "Windows shows animation effects");
    // A black ground, so what is left of a page's colour is what is unveiled.
    crate::platform::set_page_ground(Some([0, 0, 0]), Some([0, 0, 0]));
    let root = std::env::temp_dir().join(format!("zephium-tab-fade-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let window = Host::new();
    let _ = unsafe { ShowWindow(window.0, SW_SHOWNOACTIVATE) };
    let stack = |of: HWND, over: HWND| {
        unsafe {
            SetWindowPos(
                of,
                Some(over),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            )
        }
        .unwrap();
    };
    // The screen itself is read, so nothing may lie over the window.
    stack(window.0, HWND_TOPMOST);
    let mut context = wry::WebContext::new(Some(root.clone()));
    let mut build = |colour: &str| {
        let view = WebViewBuilder::new_with_web_context(&mut context)
            .with_html(format!("<body style='background:{colour}'>"))
            .with_visible(true)
            .with_focused(false)
            .with_additional_browser_args(crate::network::browser_arguments())
            .build_as_child(&window)
            .unwrap();
        let painted = Rc::new(Cell::new(false));
        while !painted.get() {
            let seen = painted.clone();
            let asked = Rc::new(Cell::new(false));
            let answered = asked.clone();
            assert!(evaluate_passively(
                &view.webview(),
                "document.readyState==='complete'&&!!document.body.style.background",
                move |value| {
                    seen.set(value.as_deref() == Some("true"));
                    answered.set(true);
                }
            ));
            until(|| asked.get(), 10);
        }
        view
    };
    let chrome = build("blue");
    let (first, second) = (build("red"), build("lime"));
    for view in [&first, &second] {
        view.set_visible(false).unwrap();
    }
    let mut client = RECT::default();
    unsafe { GetClientRect(window.0, &mut client) }.unwrap();
    chrome
        .set_bounds(wry::Rect {
            position: wry::dpi::PhysicalPosition::new(0, 0).into(),
            size: wry::dpi::PhysicalSize::new(client.right as u32, client.bottom as u32).into(),
        })
        .unwrap();
    stack(container(&chrome), HWND_BOTTOM);

    let scale = crate::platform::imp::stage_scale(window.0);
    let on_screen = |x: f64, y: f64| {
        let mut at = POINT {
            x: (x * scale) as i32,
            y: (y * scale) as i32,
        };
        assert!(unsafe { ClientToScreen(window.0, &mut at) }.as_bool());
        at
    };
    let pixel = |x: f64, y: f64| -> Rgb {
        let at = on_screen(x, y);
        let seen = unsafe {
            let screen = GetDC(None);
            let seen = GetPixel(screen, at.x, at.y).0;
            ReleaseDC(None, screen);
            seen.to_le_bytes()
        };
        (i32::from(seen[0]), i32::from(seen[1]), i32::from(seen[2]))
    };

    let on = || Arc::new(AtomicBool::new(true));
    let stage = Stage::new(window.0, 8.0, |_, _| panic!("no placement fails"));
    let (a, b) = (ItemId::from(1), ItemId::from(2));
    for (id, view) in [(a, &first), (b, &second)] {
        assert!(stage.insert_view(id, view, on(), on()));
        assert!(stage.set_ready(id));
    }
    let area = Rect::new(100.0, 40.0, 440.0, 300.0);
    let show = |id: ItemId, switched: bool| {
        if switched {
            stage.hint_motion(StageMotion::Switch);
        }
        assert!(stage.apply(Some(area), Some(Pane::Leaf(id)), &[id], Some(id)));
    };
    show(a, false);
    let deadline = Instant::now() + Duration::from_secs(8);
    while !near(pixel(320.0, 180.0), RED) {
        let at = on_screen(320.0, 180.0);
        assert!(
            Instant::now() < deadline,
            "the first page is not on the screen: {:?} there, {:?} beside it, page shown {}, \
             pointer finds the window {}",
            pixel(320.0, 180.0),
            pixel(50.0, 20.0),
            unsafe { IsWindowVisible(container(&first)) }.as_bool(),
            unsafe { GetAncestor(WindowFromPoint(at), GA_ROOT) } == window.0,
        );
        // A window brought up since may have come over it.
        stack(window.0, HWND_NOTOPMOST);
        stack(window.0, HWND_TOPMOST);
        wait(100);
    }
    assert_eq!(pixel(50.0, 20.0), pixel(60.0, 20.0));
    assert!(near(pixel(50.0, 20.0), BLUE));
    wait(300);
    let focus = unsafe { GetFocus() };

    // The page's own colour over time, from the switch on.
    let switch = |id: ItemId, channel: fn(Rgb) -> i32, other: fn(Rgb) -> i32| {
        let started = Instant::now();
        show(id, true);
        let mut seen = Vec::new();
        while started.elapsed() < Duration::from_millis(500) {
            let now = pixel(320.0, 180.0);
            // The page left may hold the screen for the frame it is read in.
            if other(now) < 128 {
                seen.push((started.elapsed().as_millis(), channel(now)));
            }
            let turn = Instant::now() + Duration::from_millis(2);
            until(|| Instant::now() > turn, 1);
        }
        println!("{seen:?}");
        seen
    };
    for round in 0..6 {
        let seen = if round % 2 == 0 {
            switch(b, |c| c.1, |c| c.0)
        } else {
            switch(a, |c| c.0, |c| c.1)
        };
        // Dim in its first frame, and never dimmer again than it has been.
        assert!(seen[0].1 < 200, "round {round}: a flash of the whole page");
        assert!(
            seen.windows(2).all(|pair| pair[1].1 + 3 >= pair[0].1),
            "round {round}"
        );
        assert!(seen.iter().any(|(_, light)| (40..235).contains(light)));
        let whole = seen.iter().find(|(_, light)| *light >= 250).unwrap().0;
        assert!(whole <= 260, "round {round}: whole after {whole} ms");
        assert!(!tab_fade::is_present(container(if round % 2 == 0 {
            &second
        } else {
            &first
        })));
    }

    // Five switches at once end on the last, whole, with nothing left over.
    for id in [b, a, b, a, b] {
        show(id, true);
        wait(25);
    }
    wait(260);
    let seen = pixel(320.0, 180.0);
    let ours = unsafe { GetAncestor(WindowFromPoint(on_screen(320.0, 180.0)), GA_ROOT) };
    assert!(
        near(seen, LIME),
        "{seen:?}, our window in front {}, veil left {}",
        ours == window.0,
        tab_fade::is_present(container(&second))
    );
    assert!(!tab_fade::is_present(container(&second)));
    assert!(tab_fade::is_veiled(container(&first)), "ready out of sight");

    // Without a switch there is no fade: the page is whole in every frame.
    show(a, false);
    until(|| pixel(320.0, 180.0).1 < 128, 10);
    for _ in 0..12 {
        let seen = pixel(320.0, 180.0);
        assert!(near(seen, RED), "{seen:?}");
        wait(4);
    }

    // A whole veil held still, to look at what it lies over and under.
    let page = container(&first);
    let middle = on_screen(320.0, 180.0);
    let beneath = unsafe { WindowFromPoint(middle) };
    assert!(tab_fade::veil(page, (0, 0, 0)));
    until(|| pixel(320.0, 180.0).0 < 60, 10);
    assert_eq!(
        unsafe { WindowFromPoint(middle) },
        beneath,
        "the pointer still finds the page"
    );
    // Whoever uses the computer may bring up what they like; not this window.
    assert_eq!(unsafe { GetFocus() }, focus);
    assert_ne!(unsafe { GetForegroundWindow() }, window.0);
    // A page that moves on while it is dimmed leaves no dimmed picture behind.
    let still = PageStill::default();
    still.bind(&first);
    still.take();
    still.show();
    assert!(page_still_standing(page).is_none());
    // The interface shows in the page's rounded corner, and all round it.
    assert!(near(pixel(100.5, 40.5), BLUE), "{:?}", pixel(100.5, 40.5));
    assert!(near(pixel(90.0, 180.0), BLUE));
    // A popover over the page lies over the veil too.
    stage.set_airspace_cuts(
        "popovers",
        IndicatorCut::new(280.0, 100.0, 100.0, 120.0, 0.0)
            .into_iter()
            .collect(),
    );
    until(|| near(pixel(320.0, 180.0), BLUE), 10);
    assert!(pixel(200.0, 180.0).0 < 60, "the page beside it is veiled");
    stage.set_airspace_cuts("popovers", Vec::new());

    // Joined by a second page, the first is left as it is.
    tab_fade::settle(page);
    until(|| near(pixel(150.0, 180.0), RED), 10);
    still.take();
    still.show();
    assert!(page_still_standing(page).is_some());
    still.lift();
    stage.hint_motion(StageMotion::Switch);
    let split = Pane::Branch {
        axis: Axis::Row,
        ratio: 0.5,
        a: Box::new(Pane::Leaf(a)),
        b: Box::new(Pane::Leaf(b)),
    };
    assert!(stage.apply(Some(area), Some(split), &[a, b], Some(b)));
    assert!(tab_fade::is_present(container(&second)));
    let mut dimmed = false;
    for _ in 0..20 {
        let (left, right) = (pixel(150.0, 180.0), pixel(480.0, 180.0));
        assert!(near(left, RED), "{left:?}");
        dimmed |= right.1 < 235 && right.0 < 60;
        wait(4);
    }
    assert!(dimmed, "the page that joined it fades in");
    until(|| near(pixel(480.0, 180.0), LIME), 10);

    // Resized while it fades, a page is whole at once; so is one behind a
    // preview's ground, and none is left when fading is turned off.
    show(a, true);
    show(b, true);
    assert!(tab_fade::is_present(container(&second)));
    let smaller = Rect::new(100.0, 40.0, 400.0, 280.0);
    assert!(stage.apply(Some(smaller), Some(Pane::Leaf(b)), &[b], Some(b)));
    until(|| !tab_fade::is_present(container(&second)), 10);
    show(a, true);
    assert!(tab_fade::is_present(page));
    stage.set_airspace_cuts(
        "peek",
        IndicatorCut::new(100.0, 40.0, 440.0, 300.0, 0.0)
            .into_iter()
            .collect(),
    );
    assert!(!tab_fade::is_present(page));
    stage.set_airspace_cuts("peek", Vec::new());
    assert!(tab_fade::is_veiled(container(&second)));
    tab_fade::enable(false);
    tab_fade::refresh();
    assert!(!tab_fade::is_present(container(&second)));
    show(b, true);
    assert!(!tab_fade::is_present(container(&second)));
    assert!(!tab_fade::is_present(page));
    tab_fade::enable(true);

    // One of Zephium's own pages in front: nothing of the web fades.
    stage.hint_motion(StageMotion::Switch);
    assert!(stage.apply(None, None, &[], None));
    assert!(tab_fade::is_veiled(page) && tab_fade::is_veiled(container(&second)));
    // A closed page takes its veil with it.
    stage.remove_view(a);
    assert!(!tab_fade::is_present(page));

    crate::platform::set_page_ground(None, None);
    drop(stage);
    drop((first, second, chrome));
    drop(context);
    drop(window);
    let _ = std::fs::remove_dir_all(&root);
}
