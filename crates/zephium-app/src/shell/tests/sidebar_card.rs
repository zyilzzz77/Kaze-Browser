use super::*;
use std::sync::atomic::Ordering;

fn raise_hidden_card(shell: &mut Shell) {
    shell.handle(Command::SetSidebarHidden(true));
    shell.handle(Command::PeekSidebar {
        peek: true,
        slide: true,
    });
    assert!(shell.windows.focused().unwrap().sidebar_peek);
}

#[test]
fn live_hidden_card_resize_uses_the_admitted_width_and_preserves_the_motion_target() {
    let (mut shell, engine, _) = setup();
    shell.handle(Command::Bootstrap);
    raise_hidden_card(&mut shell);
    let window = shell.windows.focused().unwrap().id;
    engine.chrome_raises.lock().unwrap().clear();

    for width in [340.0, 180.0, 460.0] {
        shell.handle(Command::SetSidebarWidth(width, false));
        let call = *engine.chrome_raises.lock().unwrap().last().unwrap();
        assert_eq!(
            call,
            ChromeRaise {
                window,
                raised: true,
                card: Rect::new(2.0, 8.0, width + 16.0, 784.0),
                slide: true,
                dispatch: NativeDispatch::Scheduled,
            }
        );
        assert_eq!(
            shell.windows.focused().unwrap().metrics.sidebar_width,
            width
        );
    }
    shell.handle(Command::SetWindowSize(Size::new(800.0, 600.0)));
    assert_eq!(
        engine.chrome_raises.lock().unwrap().last().unwrap().card,
        Rect::new(2.0, 8.0, 476.0, 584.0)
    );
    assert_eq!(engine.chrome_raises.lock().unwrap().len(), 4);
}

#[test]
fn lowering_pinning_reload_and_window_hide_retire_card_resize_replay() {
    for command in [
        Command::PeekSidebar {
            peek: false,
            slide: true,
        },
        Command::SetSidebarHidden(false),
        Command::Bootstrap,
        Command::SetWindowVisible(false),
    ] {
        let (mut shell, engine, _) = setup();
        shell.handle(Command::Bootstrap);
        raise_hidden_card(&mut shell);
        shell.handle(command);
        assert!(!shell.windows.focused().unwrap().sidebar_peek);
        assert!(!engine.chrome_raises.lock().unwrap().last().unwrap().raised);
        shell.handle(Command::SetWindowVisible(true));
        engine.chrome_raises.lock().unwrap().clear();
        shell.handle(Command::SetSidebarWidth(320.0, false));
        assert!(engine.chrome_raises.lock().unwrap().is_empty());
    }
}

#[test]
fn invalid_peek_cannot_arm_resize_replay() {
    let (mut shell, engine, _) = setup();
    shell.handle(Command::PeekSidebar {
        peek: true,
        slide: true,
    });
    assert!(engine.chrome_raises.lock().unwrap().is_empty());
    shell.handle(Command::Bootstrap);
    shell.handle(Command::PeekSidebar {
        peek: true,
        slide: true,
    });
    assert!(!shell.windows.focused().unwrap().sidebar_peek);
    assert!(engine.chrome_raises.lock().unwrap().is_empty());

    raise_hidden_card(&mut shell);
    // An invalid request cannot retain an earlier card target.
    shell.windows.focused_mut().unwrap().metrics.sidebar_hidden = false;
    shell.handle(Command::PeekSidebar {
        peek: true,
        slide: true,
    });
    assert!(!shell.windows.focused().unwrap().sidebar_peek);
    assert!(!engine.chrome_raises.lock().unwrap().last().unwrap().raised);

    shell.handle(Command::SetWindowVisible(false));
    shell.handle(Command::SetSidebarHidden(true));
    engine.chrome_raises.lock().unwrap().clear();
    shell.handle(Command::PeekSidebar {
        peek: true,
        slide: true,
    });
    assert!(!shell.windows.focused().unwrap().sidebar_peek);
    shell.handle(Command::SetWindowVisible(true));
    shell.handle(Command::SetSidebarWidth(320.0, false));
    assert!(engine.chrome_raises.lock().unwrap().is_empty());
}

#[test]
fn rejected_and_unsupported_native_raise_do_not_arm_resize_replay() {
    for refusal in [NativeDispatch::Rejected, NativeDispatch::Unsupported] {
        let (mut shell, engine, _) = setup();
        shell.handle(Command::Bootstrap);
        shell.handle(Command::SetSidebarHidden(true));
        engine
            .reject_native_dispatch
            .store(refusal == NativeDispatch::Rejected, Ordering::Release);
        engine
            .unsupported_chrome_raise
            .store(refusal == NativeDispatch::Unsupported, Ordering::Release);
        shell.handle(Command::PeekSidebar {
            peek: true,
            slide: true,
        });
        assert_eq!(
            engine
                .chrome_raises
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .dispatch,
            refusal
        );
        assert!(!shell.windows.focused().unwrap().sidebar_peek);
        engine
            .reject_native_dispatch
            .store(false, Ordering::Release);
        engine
            .unsupported_chrome_raise
            .store(false, Ordering::Release);
        engine.chrome_raises.lock().unwrap().clear();
        shell.handle(Command::SetSidebarWidth(320.0, false));
        assert!(engine.chrome_raises.lock().unwrap().is_empty());
    }
}

#[test]
fn refused_refresh_keeps_prior_intent_but_refused_lower_retires_it() {
    let (mut shell, engine, _) = setup();
    shell.handle(Command::Bootstrap);
    raise_hidden_card(&mut shell);
    engine.reject_native_dispatch.store(true, Ordering::Release);
    shell.handle(Command::SetSidebarWidth(320.0, false));
    assert_eq!(
        engine
            .chrome_raises
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .dispatch,
        NativeDispatch::Rejected
    );
    assert!(shell.windows.focused().unwrap().sidebar_peek);
    engine
        .reject_native_dispatch
        .store(false, Ordering::Release);
    shell.handle(Command::SetSidebarWidth(360.0, false));
    assert_eq!(
        engine
            .chrome_raises
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .dispatch,
        NativeDispatch::Scheduled
    );

    engine.reject_native_dispatch.store(true, Ordering::Release);
    shell.handle(Command::PeekSidebar {
        peek: false,
        slide: false,
    });
    assert_eq!(
        engine
            .chrome_raises
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .dispatch,
        NativeDispatch::Rejected
    );
    assert!(!shell.windows.focused().unwrap().sidebar_peek);
    engine
        .reject_native_dispatch
        .store(false, Ordering::Release);
    engine.chrome_raises.lock().unwrap().clear();
    shell.handle(Command::SetSidebarWidth(400.0, false));
    assert!(engine.chrome_raises.lock().unwrap().is_empty());
}

#[test]
fn peek_intent_belongs_to_its_window_and_shutdown_retires_every_window() {
    let (mut shell, engine, _) = setup();
    shell.handle(Command::Bootstrap);
    raise_hidden_card(&mut shell);
    let first = shell.windows.focused().unwrap();
    let (first_id, profile, space) = (first.id, first.profile, first.space);
    let second_id = shell
        .windows
        .create(WindowKind::Main, profile, space, Size::new(900.0, 700.0));
    assert!(!shell.windows.focused().unwrap().sidebar_peek);
    engine.chrome_raises.lock().unwrap().clear();
    shell.handle(Command::SetSidebarWidth(320.0, false));
    assert!(engine.chrome_raises.lock().unwrap().is_empty());
    assert!(shell.windows.get(first_id).unwrap().sidebar_peek);
    raise_hidden_card(&mut shell);
    shell.handle(Command::SetSidebarWidth(360.0, false));
    assert_eq!(
        engine.chrome_raises.lock().unwrap().last().unwrap().window,
        second_id
    );
    assert_eq!(
        shell.windows.get(first_id).unwrap().metrics.sidebar_width,
        240.0
    );

    let (ack, done) = sync_channel(1);
    shell.handle(Command::Shutdown {
        deadline: test_shutdown_deadline(),
        ack,
    });
    assert_eq!(done.recv().unwrap(), ShutdownOutcome::Clean);
    assert!(shell.windows.iter().all(|window| !window.sidebar_peek));
    engine.chrome_raises.lock().unwrap().clear();
    shell.handle(Command::SetSidebarWidth(400.0, false));
    shell.handle(Command::PeekSidebar {
        peek: true,
        slide: true,
    });
    assert!(engine.chrome_raises.lock().unwrap().is_empty());
}

#[test]
fn a_hidden_card_is_resized_from_a_guide_at_its_own_edge() {
    let (mut shell, engine, _) = setup();
    shell.handle(Command::Bootstrap);
    raise_hidden_card(&mut shell);
    let window = shell.windows.focused().unwrap().id;
    let width = shell.windows.focused().unwrap().metrics.sidebar_width;

    // The guide stands where the card's edge will land, over the page; the
    // card itself keeps its width until release.
    shell.handle(Command::SidebarResizeGuide(Some(300.0)));
    let card = Rect::new(2.0, 8.0, 316.0, 784.0);
    let guide = Rect::new(card.x + card.width - 2.0, card.y, 2.0, card.height);
    assert_eq!(
        engine
            .calls()
            .into_iter()
            .rfind(|call| call.starts_with("resize-guide@")),
        Some(format!("resize-guide@{window} {:?}", Some(guide)))
    );
    assert_eq!(
        shell.windows.focused().unwrap().metrics.sidebar_width,
        width
    );

    // Shown, the column is guided from its own edge as before.
    shell.handle(Command::SetSidebarHidden(false));
    shell.handle(Command::SidebarResizeGuide(Some(300.0)));
    let padding = shell.windows.focused().unwrap().metrics.padding;
    assert!(engine
        .calls()
        .into_iter()
        .rfind(|call| call.starts_with("resize-guide@"))
        .is_some_and(|call| call.contains(&format!("x: {:?}", padding + 300.0 - 2.0))));
}

#[test]
fn switching_layouts_from_settings_leaves_no_card_and_every_tab_opens() {
    let (mut shell, engine, screen) = setup();
    shell.handle(Command::Bootstrap);
    let first = active_id(&screen);
    navigate_and_commit(&mut shell, first, "first.example");
    shell.handle(Command::Open);
    let second = active_id(&screen);
    navigate_and_commit(&mut shell, second, "second.example");
    raise_hidden_card(&mut shell);
    let top = layout::TOP_BAR_HEIGHT;
    let gutter = layout::HIDDEN_PAGE_GUTTER;

    for (value, page) in [
        ("horizontal", Rect::new(8.0, top, 1184.0, 800.0 - top - 8.0)),
        // The column is hidden, so the page begins at its narrow gutter.
        (
            "vertical",
            Rect::new(gutter, 8.0, 1200.0 - 8.0 - gutter, 784.0),
        ),
        ("horizontal", Rect::new(8.0, top, 1184.0, 800.0 - top - 8.0)),
    ] {
        shell.handle_operation(Command::ShowBrowserPage(Some(crate::BrowserPage::Settings)));
        shell.operation_set_app_setting("ui.tab-layout".into(), value.into());
        if value == "horizontal" {
            assert!(!shell.windows.focused().unwrap().sidebar_peek);
            assert!(!engine.chrome_raises.lock().unwrap().last().unwrap().raised);
            // A peek still on its way from the sidebar that just left.
            engine.chrome_raises.lock().unwrap().clear();
            shell.handle(Command::PeekSidebar {
                peek: true,
                slide: true,
            });
            assert!(!shell.windows.focused().unwrap().sidebar_peek);
            assert!(engine.chrome_raises.lock().unwrap().is_empty());
        }
        for id in [first, second] {
            shell.handle_operation(Command::Activate(id));
            assert_eq!(shell.active_browser_page(), None);
            assert_eq!(active_id(&screen), id);
            assert_eq!(
                *engine.layout_regions.lock().unwrap().last().unwrap(),
                Some(page)
            );
        }
        shell.handle_operation(Command::ShowBrowserPage(Some(crate::BrowserPage::Settings)));
        shell.handle_operation(Command::Open);
        assert_eq!(shell.active_browser_page(), None);
        assert!(![first, second].contains(&active_id(&screen)));
    }
}
