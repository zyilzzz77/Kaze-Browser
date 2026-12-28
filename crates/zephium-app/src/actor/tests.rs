use super::*;
use zephium_core::blocker::ContentPolicyGeneration;
use zephium_core::ids::{ItemId, ProfileId};
use zephium_core::ports::engine::EngineEvent;

use crate::shell::tests::{FakeChrome, FakeEngine, FakeStore, ImmediateAllowAllCompiler};

fn spawn_with_test_workers(
    spawner: impl FnMut(&'static str, WorkerTask) -> std::io::Result<WorkerThread>,
) -> Result<Handle, SpawnFailure> {
    spawn_with_worker_spawner(
        ShellHandoff {
            engine: Arc::new(FakeEngine::default()),
            store: Arc::new(FakeStore::default()),
            blocker: Arc::new(ImmediateAllowAllCompiler),
            agent_lifecycle: NoAgentLifecycle,
            profile_cleanup: None,
            terminal_failure: Box::new(|_| {}),
            chrome: Arc::new(FakeChrome),
            emit: Box::new(|_| {}),
        },
        spawner,
    )
}

fn test_shutdown_deadline() -> std::time::Instant {
    std::time::Instant::now() + END_TO_END_SHUTDOWN_TIMEOUT
}

#[test]
fn every_worker_spawn_refusal_is_reported_after_bounded_cleanup() {
    for target in ["zephium-store-reader", "zephium-shell", "zephium-timer"] {
        let failure = match spawn_with_test_workers(|name, task| {
            if name == target {
                drop(task);
                Err(std::io::Error::other("injected worker refusal"))
            } else {
                spawn_worker(name, task)
            }
        }) {
            Ok(_) => panic!("the selected worker spawn must be refused"),
            Err(failure) => failure,
        };
        assert!(failure.worker_cleanup_proven(), "{target} cleanup");
        assert!(matches!(
            (target, failure.error()),
            ("zephium-store-reader", SpawnError::StoreReader(_))
                | ("zephium-shell", SpawnError::Actor(_))
                | ("zephium-timer", SpawnError::Timer(_))
        ));
    }
}

#[test]
fn disconnected_actor_handoff_is_reported_after_bounded_cleanup() {
    let failure = match spawn_with_test_workers(|name, task| {
        if name == "zephium-shell" {
            // Drop the real waiter (and therefore the one-shot receiver), but
            // return a successfully-created worker to exercise handoff
            // recovery rather than the actor-spawn refusal path.
            drop(task);
            spawn_worker(name, Box::new(|| {}))
        } else {
            spawn_worker(name, task)
        }
    }) {
        Ok(_) => panic!("the disconnected one-shot receiver must refuse Shell"),
        Err(failure) => failure,
    };

    assert!(failure.worker_cleanup_proven());
    assert!(matches!(failure.error(), SpawnError::ActorHandoff(_)));
}

#[test]
fn divider_release_is_a_tracked_operation() {
    assert!(tracked_operation_command(&Command::DividerRelease {
        x: None,
        y: None,
    }));
}

#[test]
fn extension_action_is_a_tracked_operation() {
    assert!(tracked_operation_command(&Command::InvokeExtensionAction {
        runtime: zephium_core::extensions::ExtensionRuntimeInstance::new(
            ProfileId::from(29),
            zephium_core::ids::ExtensionInstallId::from(31),
            zephium_core::extensions::ExtensionRuntimeGeneration::INITIAL,
        ),
        revision: zephium_core::extensions::ExtensionActionRevision::INITIAL,
        anchor: zephium_core::extensions::ExtensionPopupAnchor::new(
            zephium_core::geometry::Rect::new(8.0, 12.0, 28.0, 28.0),
        )
        .unwrap(),
        menu: None,
    }));
}

#[test]
fn exact_content_policy_retry_is_a_tracked_operation() {
    assert!(tracked_operation_command(&Command::RetryContentPolicy {
        profile: ProfileId::from(17),
        failed_generation: ContentPolicyGeneration::new(9).unwrap(),
    }));
    assert!(tracked_operation_command(
        &Command::RetryFocusedContentPolicy {
            failed_generation: ContentPolicyGeneration::new(9).unwrap(),
        }
    ));
    assert!(tracked_operation_command(
        &Command::SetFocusedContentBlockerEnabled(true)
    ));
    assert!(tracked_operation_command(
        &Command::RefreshContentBlockerSources
    ));
}

#[test]
fn content_policy_status_query_is_ordered_and_fails_boundedly_when_sealed() {
    let profile = ProfileId::from(23);
    let queue = CommandQueue::new();
    let handle = Handle::new(queue.clone());

    let request = handle.content_policy_status(profile);
    let Command::ContentPolicyStatus {
        profile: requested,
        reply,
    } = queue.try_recv().expect("query is admitted")
    else {
        panic!("unexpected queued command");
    };
    assert_eq!(requested, profile);
    reply
        .send(ContentPolicyStatusQueryOutcome::UnknownProfile)
        .unwrap();
    assert_eq!(
        request.recv_timeout(std::time::Duration::from_millis(10)),
        ContentPolicyStatusQueryOutcome::UnknownProfile
    );

    let _shutdown = handle.shutdown();
    let rejected = handle.content_policy_status(profile);
    assert_eq!(
        rejected.recv_timeout(std::time::Duration::from_millis(10)),
        ContentPolicyStatusQueryOutcome::Unavailable
    );
}

#[test]
fn focused_content_policy_query_has_no_profile_selector_and_fails_with_revision_zero() {
    let queue = CommandQueue::new();
    let handle = Handle::new(queue.clone());

    let request = handle.focused_content_policy_status();
    let Command::FocusedContentPolicyStatus { reply } =
        queue.try_recv().expect("focused query is admitted")
    else {
        panic!("unexpected queued command");
    };
    let mut status = BlockerStatusView::unavailable();
    status.projection_revision = "0000000000000000000000000000002a".into();
    reply.send(status.clone()).unwrap();
    assert_eq!(
        request.recv_timeout(std::time::Duration::from_millis(10)),
        status
    );

    let _shutdown = handle.shutdown();
    let rejected = handle.focused_content_policy_status();
    assert_eq!(
        rejected.recv_timeout(std::time::Duration::from_millis(10)),
        BlockerStatusView::unavailable()
    );
}

#[test]
fn terminal_shutdown_discards_late_critical_callbacks() {
    let id = ItemId::from(7);
    let queue = CommandQueue::new();
    let handle = Handle::new(queue.clone());
    let _done = handle.shutdown();

    assert!(!handle.dispatch(Command::Engine(EngineEvent::Crashed { id })));
    assert!(!handle.dispatch(Command::Engine(EngineEvent::UrlChanged {
        id,
        url: "https://old.example/".into(),
    })));
    assert!(!handle.dispatch(Command::Engine(EngineEvent::UrlChanged {
        id,
        url: "https://latest.example/".into(),
    })));
    assert!(!handle.dispatch(Command::Open));
    assert!(matches!(queue.try_recv(), Some(Command::Shutdown { .. })));
    assert!(queue.try_recv().is_none());

    queue.close_and_drain();
    assert!(queue.try_recv().is_none());
    assert!(!handle.dispatch(Command::Open));
}

#[test]
fn last_public_handle_closes_actor_queue_and_wakes_ticker() {
    let queue = CommandQueue::new();
    let first = Handle::new(queue.clone());
    let last = first.clone();
    drop(first);

    let completion = last.shutdown();
    drop(last);

    assert!(matches!(
        queue.try_push(Command::Tick),
        Err(TryPushError::Closed(_))
    ));
    assert!(!queue.wait_for_tick(std::time::Duration::ZERO));
    let pending = queue.recv().expect("accepted shutdown remains ordered");
    finish_unprocessed_command(pending, ShutdownOutcome::Clean);
    assert_eq!(completion.recv().unwrap(), ShutdownOutcome::Clean);
    assert!(queue.recv().is_none());
}

#[test]
fn handle_count_overflow_seals_instead_of_aborting_or_underflowing() {
    let queue = CommandQueue::new();
    let handle = Handle::new(queue.clone());
    queue.inner.state.lock().unwrap().handles = usize::MAX;

    let uncounted = handle.clone();

    assert!(!uncounted.counted);
    assert!(matches!(
        queue.try_push(Command::Tick),
        Err(TryPushError::Closed(_))
    ));
    drop(uncounted);
    drop(handle);
}

#[test]
fn unexpected_handle_release_seals_without_panicking() {
    let queue = CommandQueue::new();

    let _ = queue.release_handle();

    assert!(matches!(
        queue.try_push(Command::Tick),
        Err(TryPushError::Closed(_))
    ));
    assert!(!queue.wait_for_tick(std::time::Duration::ZERO));
}

#[test]
fn terminal_cancellation_can_overtake_unconsumed_startup_admission() {
    let gate = ActorStartupGate::new();

    assert!(gate.admit());
    assert!(gate.cancel());
    assert!(!gate.wait_for_admission());
    assert!(!gate.admit());
}

#[test]
fn compatibility_startup_commit_is_irrevocable() {
    let gate = ActorStartupGate::new();

    assert!(gate.admit());
    assert!(gate.commit_admission());
    assert!(!gate.cancel());
    assert!(gate.wait_for_admission());
}

#[test]
fn dependency_callback_handle_is_weak_and_never_keeps_actor_open() {
    let queue = CommandQueue::new();
    let handle = Handle::new(queue.clone());
    let callback = handle.callback_handle();
    assert!(callback.dispatch(Command::Tick));
    assert!(queue.try_recv().is_some());

    drop(handle);
    assert!(!callback.dispatch(Command::Tick));
    drop(queue);
    assert!(!callback.dispatch(Command::Tick));
}

#[test]
fn actor_exit_guard_makes_a_pending_shutdown_terminal() {
    let queue = CommandQueue::new();
    let (ack, completion) = sync_channel(1);
    queue
        .try_push(Command::Shutdown {
            deadline: test_shutdown_deadline(),
            ack,
        })
        .ok()
        .unwrap();

    {
        let _guard = ActorExitGuard(queue.clone());
    }

    assert_eq!(completion.recv().unwrap(), ShutdownOutcome::Unclean);
    assert!(matches!(
        queue.try_push(Command::Tick),
        Err(TryPushError::Closed(_))
    ));
}

#[test]
fn shutdown_on_a_permanently_closed_actor_is_terminal() {
    let queue = CommandQueue::new();
    let handle = Handle::new(queue.clone());
    let drained = queue.close_and_drain();
    assert!(drained.is_empty());

    assert_eq!(handle.shutdown().recv().unwrap(), ShutdownOutcome::Unclean);
}

#[test]
fn composition_shutdown_preserves_an_earlier_deadline_and_clamps_a_later_one() {
    let earlier = std::time::Instant::now() + std::time::Duration::from_millis(5);
    let queue = CommandQueue::new();
    let handle = Handle::new(queue);
    let request = handle.shutdown_with_deadline(earlier);
    assert_eq!(request.deadline(), earlier);
    drop(request);
    drop(handle);

    let too_late = std::time::Instant::now() + std::time::Duration::from_secs(1);
    let queue = CommandQueue::new();
    let handle = Handle::new(queue);
    let request = handle.shutdown_with_deadline(too_late);
    assert!(request.deadline() < too_late);
}

#[test]
fn browser_pages_cross_the_tracked_operation_admission_boundary() {
    let queue = CommandQueue::new();
    let handle = Handle::new(queue.clone());
    for (index, page) in [
        Some(crate::BrowserPage::Settings),
        Some(crate::BrowserPage::History),
        Some(crate::BrowserPage::Downloads),
        None,
    ]
    .into_iter()
    .enumerate()
    {
        let operation_id = format!("{index:016x}");
        assert!(handle.dispatch_operation(operation_id.clone(), Command::ShowBrowserPage(page)));
        let Command::Operation {
            operation_id: admitted,
            command,
        } = queue.try_recv().expect("admitted browser request")
        else {
            panic!("expected tracked operation");
        };
        assert_eq!(admitted, operation_id);
        assert!(matches!(*command,Command::ShowBrowserPage(actual) if actual == page));
    }
    assert!(!handle.dispatch_operation(
        "0000000000000004".into(),
        Command::BrowserChromeRestored {
            revision: 1,
            applied: true
        }
    ));
    assert!(queue.try_recv().is_none());
}

#[test]
fn essentials_cross_the_tracked_operation_admission_boundary() {
    let queue = CommandQueue::new();
    let handle = Handle::new(queue.clone());
    let id = ItemId::from(41_u128);
    let before = Some(ItemId::from(42_u128));
    for essential in [true, false] {
        assert!(handle.dispatch_operation(
            "0000000000000001".into(),
            Command::SetTabEssential {
                id,
                essential,
                before
            }
        ));
        let Command::Operation { command, .. } = queue.try_recv().expect("admitted move") else {
            panic!("expected tracked operation");
        };
        assert!(
            matches!(*command,Command::SetTabEssential {id: actual,essential: actual_essential,before: actual_before} if actual == id && actual_essential == essential && actual_before == before)
        );
    }
}

#[test]
fn a_brief_os_focus_loss_is_not_coalesced_away_by_focus_return() {
    let queue = CommandQueue::new();
    assert!(queue.try_push(Command::SetWindowFocused(false)).is_ok());
    assert!(queue.try_push(Command::SetWindowFocused(true)).is_ok());
    assert!(matches!(
        queue.try_recv(),
        Some(Command::SetWindowFocused(false))
    ));
    assert!(matches!(
        queue.try_recv(),
        Some(Command::SetWindowFocused(true))
    ));
}

#[test]
fn scoped_launcher_actions_cross_the_real_operation_admission_boundary() {
    let queue = CommandQueue::new();
    let handle = Handle::new(queue.clone());
    let context = zephium_ipc::SearchContext {
        window_id: "window".into(),
        session_id: "0000000000000001".into(),
        request_id: "request-1".into(),
        profile_id: "p".into(),
        space_id: "s".into(),
    };
    let action = zephium_ipc::SearchAction::OpenUrl {
        url: "https://example.com/".into(),
    };
    assert!(handle.dispatch_operation(
        "0000000000000001".into(),
        Command::RunSearchAction {
            context: Box::new(context.clone()),
            action: action.clone(),
            background: false,
            replace: None,
            new_mini: false,
        }
    ));
    let Command::Operation { command, .. } = queue.try_recv().unwrap() else {
        panic!("tracked command required");
    };
    assert!(
        matches!(*command,Command::RunSearchAction{context:actual,action:actual_action,..} if *actual==context&&actual_action==action)
    );
    assert!(!handle.dispatch_operation(
        "0000000000000002".into(),
        Command::CancelSearch {
            session_id: context.session_id
        }
    ));
}

#[test]
fn visit_title_wakes_do_not_get_postponed_by_later_titles() {
    let queue = CommandQueue::new();
    let now = std::time::Instant::now();
    queue.schedule_visit_titles(now);
    queue.schedule_visit_titles(now + std::time::Duration::from_secs(1));
    assert!(matches!(
        queue.wait_for_timer(now + std::time::Duration::from_secs(60)),
        TimerWake::VisitTitles
    ));
    queue.stop_ticker();
    queue.schedule_visit_titles(now);
    assert!(matches!(queue.wait_for_timer(now), TimerWake::Stopped));
}

/// What the interface asks for is let in only if it is listed; a command the
/// shell answers but the list forgot is refused without a trace, as every
/// button of the link preview once was.
#[test]
fn every_operation_the_shell_answers_is_let_in() {
    let names = |source: &str, start: &str, end: &str| {
        let body = source.split_once(start).unwrap().1;
        let body = body.split_once(end).unwrap().0;
        body.lines()
            .filter_map(|line| {
                let line = line.trim_start().trim_start_matches("| ");
                let name = line.strip_prefix("Command::")?;
                Some(
                    name.split(|c: char| !c.is_ascii_alphanumeric())
                        .next()?
                        .to_owned(),
                )
            })
            .collect::<std::collections::BTreeSet<_>>()
    };
    let listed = names(
        include_str!("mod.rs"),
        "fn tracked_operation_command",
        "\n}\n",
    );
    let answered = names(
        include_str!("../shell/operations.rs"),
        "match command {",
        "\n            _ =>",
    );
    assert!(answered.len() > 20, "{answered:?}");
    // Work's own switch is let in by a line of its own.
    let forgotten: Vec<_> = answered
        .difference(&listed)
        .filter(|name| *name != "SetWorkScreenshots")
        .collect();
    assert!(forgotten.is_empty(), "{forgotten:?}");

    let window = 7;
    for action in [
        crate::MiniAction::Close,
        crate::MiniAction::Resize,
        crate::MiniAction::OpenInMain,
        crate::MiniAction::OpenInSplit,
        crate::MiniAction::Back,
    ] {
        assert!(tracked_operation_command(&Command::Mini { window, action }));
    }
}
