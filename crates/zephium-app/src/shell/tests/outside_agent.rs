//! What an outside agent may reach, and what it may never learn or change.

use super::*;
use crate::{
    AgentSpace, AgentTab, AgentTabAct, AgentTabAnswer, AgentTabRefusal, AgentTabReply,
    AgentTabState, AgentTabs, SpaceCommand,
};
use std::time::{Duration, Instant};
use zephium_core::spaces::SpaceLook;

fn browsed() -> (Shell, Arc<FakeEngine>, Screen, Arc<FakeStore>) {
    let store = Arc::new(FakeStore::default());
    let (mut shell, engine, screen) = setup_with(store.clone());
    shell.handle(Command::Bootstrap);
    (shell, engine, screen, store)
}

type Answers = Arc<Mutex<Vec<AgentTabAnswer>>>;

fn send(shell: &mut Shell, space: AgentSpace, act: AgentTabAct) -> Answers {
    let answers = Answers::default();
    let sink = answers.clone();
    shell.handle(Command::AgentTabs {
        space,
        act,
        done: crate::AgentTabCompletion::new(move |answer| sink.lock().unwrap().push(answer)),
    });
    answers
}

fn ask_in(shell: &mut Shell, space: AgentSpace, act: AgentTabAct) -> AgentTabAnswer {
    let answers = send(shell, space, act);
    let mut answers = answers.lock().unwrap();
    assert_eq!(answers.len(), 1, "one request has one answer");
    answers.remove(0)
}

fn ask(shell: &mut Shell, act: AgentTabAct) -> AgentTabAnswer {
    ask_in(shell, AgentSpace::Active, act)
}

fn tabs(answer: AgentTabAnswer) -> AgentTabs {
    match answer {
        Ok(AgentTabReply::Tabs(tabs)) => tabs,
        other => panic!("expected tabs, got {other:?}"),
    }
}

fn tab(answer: AgentTabAnswer) -> AgentTabState {
    match answer {
        Ok(AgentTabReply::Tab(tab)) => tab,
        other => panic!("expected a tab, got {other:?}"),
    }
}

fn listed(shell: &mut Shell) -> Vec<ItemId> {
    tabs(ask(shell, AgentTabAct::List))
        .tabs
        .iter()
        .map(|tab| tab.id)
        .collect()
}

fn open(url: &str, focus: bool) -> AgentTabAct {
    AgentTabAct::Open {
        url: url.into(),
        focus,
    }
}

fn search(query: &str) -> AgentTabAct {
    AgentTabAct::Search {
        query: query.into(),
        since: None,
    }
}

/// Where the engine was told to take a tab.
fn sent_to(engine: &FakeEngine, id: ItemId) -> String {
    let prefix = format!("create {id} ");
    let calls = engine.calls();
    let call = calls.iter().find(|call| call.starts_with(&prefix)).unwrap();
    call[prefix.len()..].to_owned()
}

/// Every act that names a tab.
fn acts_on(id: ItemId) -> [AgentTabAct; 7] {
    [
        AgentTabAct::Focus(id),
        AgentTabAct::Close(id),
        AgentTabAct::Navigate(id, "https://else.example/".into()),
        AgentTabAct::Back(id),
        AgentTabAct::Forward(id),
        AgentTabAct::Reload(id),
        AgentTabAct::Ready(id),
    ]
}

fn front(shell: &Shell) -> (ProfileId, SpaceId, Option<ItemId>) {
    let window = shell.windows.focused().unwrap();
    (window.profile, window.space, window.active)
}

fn page(shell: &mut Shell, screen: &Screen, url: &str) -> ItemId {
    shell.handle(Command::Open);
    let id = active_id(screen);
    navigate_and_commit(shell, id, url);
    id
}

fn new_space(shell: &mut Shell, name: &str) -> SpaceId {
    shell.handle(Command::Space(Box::new(SpaceCommand::Create {
        name: name.into(),
        look: SpaceLook::default(),
    })));
    front(shell).1
}

fn switch(shell: &mut Shell, space: SpaceId) {
    shell.handle(Command::Space(Box::new(SpaceCommand::Switch(space))));
    assert_eq!(front(shell).1, space);
}

fn today(space: SpaceId) -> Placement {
    Placement::Space {
        space,
        section: SpaceSection::Today,
    }
}

fn creates(engine: &FakeEngine, id: ItemId) -> usize {
    engine
        .calls()
        .iter()
        .filter(|call| call.starts_with(&format!("create {id} ")))
        .count()
}

/// Lets the tab's page go, as idle time does.
fn discard(shell: &mut Shell, id: ItemId) {
    let probe = begin_discard(shell, id);
    let profile = shell.storage_profile_of_item(id).unwrap();
    shell.handle(Command::Engine(EngineEvent::ViewDiscarded {
        id,
        profile,
        probe,
    }));
    assert!(!shell.items.tab(id).unwrap().has_view());
    shell.residency.discard_idle_min = Duration::from_secs(60 * 60);
}

/// Brings the tab's page to the point where the engine is closing it.
fn begin_discard(shell: &mut Shell, id: ItemId) -> DiscardProbeId {
    shell.residency.warm_view_limit = 0;
    shell.residency.discard_idle_min = Duration::ZERO;
    shell.handle(Command::Tick);
    let Some(PendingDiscardProbe::Probing { probe, .. }) =
        shell.residency.discard_probes.get(&id).cloned()
    else {
        panic!("the page must be asked whether it may go");
    };
    shell.handle(Command::Engine(EngineEvent::DiscardSafety {
        id,
        probe,
        refusal: None,
    }));
    assert!(matches!(
        shell.residency.discard_probes.get(&id),
        Some(PendingDiscardProbe::Closing { .. })
    ));
    probe
}

#[test]
fn a_list_holds_the_spaces_web_tabs_in_sidebar_order_and_nothing_else() {
    let (mut shell, _engine, screen, _store) = browsed();
    let (_, space, _) = front(&shell);
    let first = active_id(&screen);
    navigate_and_commit(&mut shell, first, "one.example");
    let second = page(&mut shell, &screen, "two.example");
    let kept = ItemId::from(7_001);
    assert!(shell.items.insert_unloaded_tab(
        kept,
        Placement::Favorites { space },
        url::Url::parse("https://mail.example/").unwrap(),
        "Mail",
    ));
    let blank = ItemId::from(7_002);
    assert!(shell.items.insert_tab(blank, today(space)));
    let named = ItemId::from(7_003);
    assert!(shell.items.insert_tab(named, today(space)));
    assert!(shell.items.set_committed_url(
        named,
        url::Url::parse("https://person:secret@site.example/a").unwrap()
    ));
    // The browser's own pages, an extension's, a mini window's, and pages
    // that are not on the web.
    let hidden: Vec<ItemId> = (7_010..7_016).map(ItemId::from).collect();
    assert!(shell.items.insert_browser_tab(
        hidden[0],
        today(space),
        zephium_core::item::BrowserOwnedTab::Extensions,
    ));
    assert!(shell.items.insert_extension_tab(hidden[1], today(space)));
    assert!(shell.items.insert_tab(
        hidden[2],
        Placement::Mini {
            profile: front(&shell).0
        }
    ));
    for (id, url) in [
        (hidden[3], "about:blank"),
        (hidden[4], "http://tauri.localhost/index.html"),
        (hidden[5], "http://zephium-media.localhost/x"),
    ] {
        assert!(shell.items.insert_tab(id, today(space)));
        assert!(shell
            .items
            .set_committed_url(id, url::Url::parse(url).unwrap()));
    }

    let list = tabs(ask(&mut shell, AgentTabAct::List));

    assert_eq!(list.space, space);
    assert_eq!(list.space_name, shell.spaces.get(space).unwrap().name);
    let ids: Vec<ItemId> = list.tabs.iter().map(|tab| tab.id).collect();
    assert_eq!(ids, [kept, first, second, blank, named]);
    let of = |id: ItemId| list.tabs.iter().find(|tab| tab.id == id).unwrap();
    assert_eq!(of(kept).title, "Mail");
    assert!(of(kept).discarded);
    assert!(of(second).active && !of(second).discarded);
    assert!(!of(first).active);
    assert_eq!(of(blank).url, None);
    assert!(!of(blank).discarded);
    assert_eq!(of(named).url.as_deref(), Some("https://site.example/a"));

    for id in &hidden[..3] {
        for act in acts_on(*id) {
            assert_eq!(ask(&mut shell, act), Err(AgentTabRefusal::NotFound));
        }
    }
    for id in &hidden[3..] {
        for act in acts_on(*id) {
            assert_eq!(ask(&mut shell, act), Err(AgentTabRefusal::Blocked));
        }
    }
    assert!(hidden.iter().all(|id| shell.items.get(*id).is_some()));
}

#[test]
fn a_private_tab_is_to_every_act_a_tab_that_does_not_exist() {
    let (mut shell, engine, screen, _store) = browsed();
    let regular = active_id(&screen);
    navigate_and_commit(&mut shell, regular, "regular.example");
    shell.handle(Command::Run("window.newPrivate".into()));
    let private = active_id(&screen);
    navigate_and_commit(&mut shell, private, "secret.example");
    let private_space = front(&shell).1;
    let made_up = ItemId::from(9_999);

    for shown in [true, false] {
        if !shown {
            shell.handle(Command::Run("window.showRegular".into()));
            assert!(!shell.private_shown());
        }
        let before = front(&shell);
        let calls = engine.calls().len();
        for (hidden, unknown) in acts_on(private).into_iter().zip(acts_on(made_up)) {
            let answer = ask(&mut shell, hidden);
            assert_eq!(answer, Err(AgentTabRefusal::NotFound));
            assert_eq!(answer, ask(&mut shell, unknown));
        }
        assert_eq!(listed(&mut shell), [regular]);
        for act in [AgentTabAct::List, open("https://a.example/", false)] {
            assert_eq!(
                ask_in(&mut shell, AgentSpace::Pinned(private_space), act),
                Err(AgentTabRefusal::NoSpace)
            );
        }
        assert_eq!(engine.calls().len(), calls, "nothing reached the engine");
        assert_eq!(front(&shell), before);
        assert!(!shell.outside_agent_uses(private));
    }
}

#[test]
fn nothing_an_agent_does_changes_the_screen_while_private_tabs_are_on_it() {
    let (mut shell, engine, screen, _store) = browsed();
    let (profile, space, _) = front(&shell);
    let regular = active_id(&screen);
    navigate_and_commit(&mut shell, regular, "regular.example");
    shell.handle(Command::Run("window.newPrivate".into()));
    let private = active_id(&screen);
    navigate_and_commit(&mut shell, private, "secret.example");
    let before = (front(&shell), engine.last_layout());

    assert_eq!(
        ask(&mut shell, AgentTabAct::Focus(regular)),
        Err(AgentTabRefusal::PrivateShown)
    );
    let count = shell.regular_tabs(space).len();
    assert_eq!(
        ask(&mut shell, open("https://new.example/", true)),
        Err(AgentTabRefusal::PrivateShown)
    );
    assert_eq!(shell.regular_tabs(space).len(), count);

    let opened = tab(ask(&mut shell, open("https://new.example/", false)));
    assert_eq!(opened.storage_profile, profile);
    assert_eq!(
        shell.items.get(opened.tab.id).unwrap().placement,
        today(space)
    );
    assert!(matches!(
        shell.partition_of(opened.tab.id),
        Partition::Default(owner) if owner == profile
    ));
    let moved = tab(ask(
        &mut shell,
        AgentTabAct::Navigate(regular, "https://moved.example/".into()),
    ));
    assert!(moved.tab.active, "it is still the regular tab in front");
    assert!(moved.tab.loading);
    tab(ask(&mut shell, AgentTabAct::Reload(regular)));
    tab(ask(&mut shell, AgentTabAct::Ready(regular)));

    assert_eq!((front(&shell), engine.last_layout()), before);
    assert_eq!(listed(&mut shell), [regular, opened.tab.id]);
}

#[test]
fn closing_the_regular_tab_behind_a_private_window_leaves_a_tab_to_return_to() {
    let (mut shell, _engine, screen, _store) = browsed();
    let (profile, space, _) = front(&shell);
    let first = active_id(&screen);
    navigate_and_commit(&mut shell, first, "one.example");
    let second = page(&mut shell, &screen, "two.example");
    shell.handle(Command::Run("window.newPrivate".into()));
    let private = front(&shell);

    let left = tabs(ask(&mut shell, AgentTabAct::Close(second)));
    assert_eq!(left.tabs.len(), 1);
    assert!(left.tabs[0].active, "the next tab takes its place");
    assert_eq!(shell.persisted_scope().1, Some(first));
    assert_eq!(
        shell.recently_closed.last().unwrap().url,
        "https://two.example/"
    );
    tabs(ask(&mut shell, AgentTabAct::Close(first)));
    assert_eq!(shell.persisted_scope().1, None);
    assert_eq!(front(&shell), private);

    shell.handle(Command::Run("window.showRegular".into()));
    let (now_profile, now_space, active) = front(&shell);
    assert_eq!((now_profile, now_space), (profile, space));
    let active = active.expect("a space is never shown empty");
    assert!(shell.is_untouched_new_tab(active));
}

#[test]
fn ending_the_private_window_also_finds_a_tab_after_the_regular_one_closed() {
    let (mut shell, _engine, screen, _store) = browsed();
    let only = active_id(&screen);
    navigate_and_commit(&mut shell, only, "one.example");
    shell.handle(Command::Run("window.newPrivate".into()));
    tabs(ask(&mut shell, AgentTabAct::Close(only)));

    shell.handle(Command::Close(active_id(&screen)));

    assert!(!shell.private_shown());
    let active = front(&shell).2.expect("a space is never shown empty");
    assert!(shell.is_untouched_new_tab(active));
}

#[test]
fn a_pinned_space_is_the_only_one_reached_and_never_falls_back_to_another() {
    let (mut shell, engine, screen, _store) = browsed();
    let home = front(&shell).1;
    let home_tab = active_id(&screen);
    navigate_and_commit(&mut shell, home_tab, "home.example");
    let studio = new_space(&mut shell, "Studio");
    let studio_tab = active_id(&screen);
    navigate_and_commit(&mut shell, studio_tab, "studio.example");
    switch(&mut shell, home);
    let pinned = AgentSpace::Pinned(studio);

    let list = tabs(ask_in(&mut shell, pinned, AgentTabAct::List));
    assert_eq!((list.space, list.space_name.as_str()), (studio, "Studio"));
    assert_eq!(list.tabs.len(), 1);
    assert_eq!(list.tabs[0].id, studio_tab);
    assert!(!list.tabs[0].active);
    for act in acts_on(home_tab) {
        assert_eq!(
            ask_in(&mut shell, pinned, act),
            Err(AgentTabRefusal::NotFound)
        );
    }
    for act in acts_on(studio_tab) {
        assert_eq!(ask(&mut shell, act), Err(AgentTabRefusal::NotFound));
    }

    // Work there stays out of sight and under that space's own identity.
    let layout = engine.last_layout();
    let opened = tab(ask_in(
        &mut shell,
        pinned,
        open("https://doc.example/", false),
    ));
    assert_eq!(
        Some(opened.storage_profile),
        shell.storage_profile_of_space(studio)
    );
    assert_ne!(
        Some(opened.storage_profile),
        shell.storage_profile_of_space(home)
    );
    assert_eq!(front(&shell), (front(&shell).0, home, Some(home_tab)));
    assert_eq!(engine.last_layout(), layout);

    // Focus brings the space into view on that very tab.
    let shown = tab(ask_in(&mut shell, pinned, AgentTabAct::Focus(studio_tab)));
    assert!(shown.tab.active);
    assert_eq!(front(&shell).1, studio);
    assert_eq!(front(&shell).2, Some(studio_tab));

    let other = add_inactive_named_profile(&mut shell, 88_000);
    let theirs = shell.spaces.first_for(other).unwrap();
    for gone in [theirs, SpaceId::from(123_456)] {
        for act in [
            AgentTabAct::List,
            open("https://a.example/", false),
            AgentTabAct::Ready(studio_tab),
        ] {
            assert_eq!(
                ask_in(&mut shell, AgentSpace::Pinned(gone), act),
                Err(AgentTabRefusal::NoSpace)
            );
        }
    }
    shell.handle(Command::Space(Box::new(SpaceCommand::Delete(studio))));
    assert_eq!(
        ask_in(&mut shell, pinned, AgentTabAct::List),
        Err(AgentTabRefusal::NoSpace)
    );
}

#[test]
fn a_space_never_shown_gets_its_content_policy_before_its_first_page() {
    let (mut shell, _engine, screen, store) = browsed();
    let home = front(&shell).1;
    navigate_and_commit(&mut shell, active_id(&screen), "home.example");
    let studio = new_space(&mut shell, "Studio");
    let asleep = active_id(&screen);
    navigate_and_commit(&mut shell, asleep, "studio.example");
    switch(&mut shell, home);
    shell.persist();

    for wakes in [false, true] {
        let (mut shell, engine, _screen) = setup_with(store.clone());
        shell.handle(Command::Bootstrap);
        assert_eq!(front(&shell).1, home);
        let storage = shell.storage_profile_of_space(studio).unwrap();
        let act = if wakes {
            AgentTabAct::Ready(asleep)
        } else {
            open("https://doc.example/", false)
        };

        let state = tab(ask_in(&mut shell, AgentSpace::Pinned(studio), act));

        assert!(state.live && state.tab.loading);
        let calls = engine.calls();
        let policy = calls
            .iter()
            .position(|call| call.starts_with(&format!("install-content-rules {storage} ")))
            .expect("the space got its policy");
        let created = calls
            .iter()
            .position(|call| call.starts_with(&format!("create {} ", state.tab.id)))
            .expect("the page was created");
        assert!(policy < created);
        assert_eq!(front(&shell).1, home);
    }
}

#[test]
fn a_discarded_page_comes_back_where_it_is() {
    let (mut shell, engine, screen, _store) = browsed();
    let asleep = active_id(&screen);
    navigate_and_commit(&mut shell, asleep, "asleep.example");
    let active = page(&mut shell, &screen, "active.example");
    discard(&mut shell, asleep);
    let list = tabs(ask(&mut shell, AgentTabAct::List));
    assert!(list.tabs[0].discarded);
    assert!(
        !shell.items.tab(asleep).unwrap().has_view(),
        "a list wakes nothing"
    );
    assert_eq!(
        ask(&mut shell, AgentTabAct::Back(asleep)),
        Err(AgentTabRefusal::NoHistory)
    );

    let woken = tab(ask(&mut shell, AgentTabAct::Ready(asleep)));

    assert!(woken.live && woken.tab.loading && !woken.tab.discarded);
    assert_eq!(woken.tab.url.as_deref(), Some("https://asleep.example/"));
    assert_eq!(creates(&engine, asleep), 2);
    assert_eq!(front(&shell).2, Some(active));
    assert_eq!(engine.last_layout(), [active.to_string()]);

    present_committed(&mut shell, asleep, "https://asleep.example/");
    let again = tab(ask(&mut shell, AgentTabAct::Ready(asleep)));
    assert!(!again.tab.loading);
    assert!(again.settled > woken.settled);
    assert_eq!(creates(&engine, asleep), 2, "a loaded page is left alone");
}

#[test]
fn a_page_caught_on_its_way_out_is_kept_or_loaded_again() {
    for refused in [true, false] {
        let (mut shell, engine, screen, _store) = browsed();
        let going = active_id(&screen);
        navigate_and_commit(&mut shell, going, "going.example");
        let active = page(&mut shell, &screen, "active.example");
        shell.items.set_nav_flags(going, true, false);
        let probe = begin_discard(&mut shell, going);

        let state = tab(ask(&mut shell, AgentTabAct::Ready(going)));
        assert!(!state.live && state.tab.loading);
        assert!(engine
            .calls()
            .contains(&format!("cancel-discard {going} {}", probe.0)));
        assert_eq!(
            ask(&mut shell, AgentTabAct::Back(going)),
            Err(AgentTabRefusal::Busy),
            "its history may be going with it"
        );
        assert_eq!(creates(&engine, going), 1, "the old page is not gone yet");

        let profile = shell.storage_profile_of_item(going).unwrap();
        shell.handle(Command::Engine(if refused {
            EngineEvent::ViewDiscardRefused {
                id: going,
                profile,
                probe,
            }
        } else {
            EngineEvent::ViewDiscarded {
                id: going,
                profile,
                probe,
            }
        }));

        assert_eq!(creates(&engine, going), if refused { 1 } else { 2 });
        let state = tab(ask(&mut shell, AgentTabAct::Ready(going)));
        assert!(state.live);
        assert_eq!(state.tab.loading, !refused);
        assert_eq!(front(&shell).2, Some(active));
    }
}

#[test]
fn a_tab_in_use_is_neither_suspended_nor_discarded_until_its_hold_ends() {
    let (mut shell, engine, screen, _store) = browsed();
    let used = active_id(&screen);
    navigate_and_commit(&mut shell, used, "used.example");
    page(&mut shell, &screen, "active.example");
    let dormant = |engine: &FakeEngine| {
        engine
            .calls()
            .iter()
            .rev()
            .find_map(|call| call.strip_prefix("dormant ").map(str::to_owned))
            .unwrap_or_default()
    };
    shell.residency.dormant_min = Duration::ZERO;
    shell.handle(Command::Tick);
    assert!(dormant(&engine).contains(&used.to_string()));

    let _ = ask(&mut shell, AgentTabAct::List);
    assert!(
        dormant(&engine).contains(&used.to_string()),
        "a list wakes nothing"
    );
    tab(ask(&mut shell, AgentTabAct::Ready(used)));
    assert!(!dormant(&engine).contains(&used.to_string()), "it woke");

    shell.residency.warm_view_limit = 0;
    shell.residency.discard_idle_min = Duration::ZERO;
    shell.handle(Command::SetMemoryPressure(
        zephium_core::ports::engine::MemoryPressure::Critical,
    ));
    shell.handle(Command::Tick);
    assert!(!shell.residency.discard_probes.contains_key(&used));
    assert!(!dormant(&engine).contains(&used.to_string()));

    let two_minutes = Instant::now() + Duration::from_secs(2 * 60);
    let until = &mut shell.outside_agent.held[0].1;
    assert!(*until <= two_minutes && *until > two_minutes - Duration::from_secs(30));
    *until = Instant::now();
    shell.handle(Command::Tick);
    assert!(shell.residency.discard_probes.contains_key(&used));
    assert!(shell.outside_agent.held.is_empty());
}

#[test]
fn using_a_tab_calls_off_a_check_whether_it_may_go() {
    let (mut shell, engine, screen, _store) = browsed();
    let used = active_id(&screen);
    navigate_and_commit(&mut shell, used, "used.example");
    page(&mut shell, &screen, "active.example");
    shell.residency.warm_view_limit = 0;
    shell.residency.discard_idle_min = Duration::ZERO;
    shell.handle(Command::Tick);
    let (asked, probe) = first_probing_discard(&shell);
    assert_eq!(asked, used);

    assert!(tab(ask(&mut shell, AgentTabAct::Ready(used))).live);
    shell.handle(Command::Engine(EngineEvent::DiscardSafety {
        id: used,
        probe,
        refusal: None,
    }));

    assert!(!engine
        .calls()
        .iter()
        .any(|call| call.starts_with(&format!("discard {used} "))));
    assert!(shell.items.tab(used).unwrap().has_view());
}

#[test]
fn an_agent_walking_every_tab_holds_only_the_last_few() {
    let (mut shell, _engine, screen, _store) = browsed();
    let first = active_id(&screen);
    navigate_and_commit(&mut shell, first, "zero.example");
    let mut all = vec![first];
    for n in 1..12 {
        all.push(page(&mut shell, &screen, &format!("p{n}.example")));
    }
    for id in &all {
        tab(ask(&mut shell, AgentTabAct::Ready(*id)));
    }
    let held: Vec<ItemId> = shell.outside_agent.held.iter().map(|(id, _)| *id).collect();
    assert_eq!(held, all[4..]);
    tabs(ask(&mut shell, AgentTabAct::Close(all[4])));
    assert!(!shell.outside_agent_uses(all[4]));
}

#[test]
fn work_goes_on_behind_settings_and_focus_waits_for_the_way_back() {
    let (mut shell, engine, chrome, screen) = setup_with_async_chrome();
    shell.handle(Command::Bootstrap);
    let first = active_id(&screen);
    shell.handle(Command::Navigate {
        id: first,
        input: "https://one.example/".into(),
    });
    commit_url(&mut shell, first, "https://one.example/");
    shell.handle(Command::Open);
    let second = active_id(&screen);
    shell.handle(Command::Navigate {
        id: second,
        input: "https://two.example/".into(),
    });
    commit_url(&mut shell, second, "https://two.example/");
    // Both pages have been presented; that is not what this is about.
    shell.presentation.deferred_first_content_layout.clear();
    shell.handle(Command::ShowBrowserPage(Some(crate::BrowserPage::Settings)));
    let covered = Some(crate::BrowserPage::Settings);
    assert_eq!(shell.active_browser_page(), covered);

    let opened = tab(ask(&mut shell, open("https://new.example/", false)));
    assert!(opened.live);
    tab(ask(
        &mut shell,
        AgentTabAct::Navigate(second, "https://three.example/".into()),
    ));
    tab(ask(&mut shell, AgentTabAct::Ready(first)));
    tab(ask(&mut shell, AgentTabAct::Reload(first)));
    tabs(ask(&mut shell, AgentTabAct::Close(opened.tab.id)));
    assert_eq!(shell.active_browser_page(), covered);
    assert!(engine.last_layout().is_empty());
    assert!(shell.browser_return.is_none());

    // What cannot be done is said at once and leaves Settings open.
    assert_eq!(
        ask(&mut shell, AgentTabAct::Focus(ItemId::from(9_999))),
        Err(AgentTabRefusal::NotFound)
    );
    assert_eq!(
        ask(&mut shell, open("zephium://settings", true)),
        Err(AgentTabRefusal::Blocked)
    );
    assert!(shell.browser_return.is_none());

    let waiting = send(&mut shell, AgentSpace::Active, AgentTabAct::Focus(first));
    assert!(waiting.lock().unwrap().is_empty());
    assert_eq!(shell.active_browser_page(), covered);
    assert_eq!(
        ask(&mut shell, AgentTabAct::Focus(second)),
        Err(AgentTabRefusal::Busy)
    );
    let (revision, _) = chrome.complete_browser_return(true);
    shell.browser_chrome_restored(revision, true);

    let answer = waiting.lock().unwrap().pop().expect("it was answered");
    assert!(tab(answer).tab.active);
    assert_eq!(shell.active_browser_page(), None);
    assert_eq!(front(&shell).2, Some(first));
    assert_eq!(engine.last_layout(), [first.to_string()]);
}

#[test]
fn a_refused_way_back_from_settings_leaves_nothing_opened() {
    let (mut shell, _engine, chrome, screen) = setup_with_async_chrome();
    shell.handle(Command::Bootstrap);
    let first = active_id(&screen);
    shell.handle(Command::ShowBrowserPage(Some(crate::BrowserPage::Settings)));

    let answered = Arc::new(Mutex::new(false));
    let dropped = Arc::downgrade(&answered);
    let sink = answered.clone();
    drop(answered);
    shell.handle(Command::AgentTabs {
        space: AgentSpace::Active,
        act: open("https://new.example/", true),
        done: crate::AgentTabCompletion::new(move |_| *sink.lock().unwrap() = true),
    });
    assert!(dropped.upgrade().is_some(), "the request is waiting");
    let (revision, _) = chrome.complete_browser_return(false);
    shell.browser_chrome_restored(revision, false);

    // The handle turns a completion that went unanswered into a refusal.
    assert!(dropped.upgrade().is_none());
    assert_eq!(listed(&mut shell), [first]);
}

#[test]
fn a_tab_opened_in_front_is_shown_and_one_behind_is_not() {
    let (mut shell, engine, screen, _store) = browsed();
    let first = active_id(&screen);
    navigate_and_commit(&mut shell, first, "one.example");

    let behind = tab(ask(&mut shell, open("https://behind.example/", false)));
    assert!(!behind.tab.active && behind.live && behind.tab.loading);
    assert_eq!(behind.tab.url, None, "nothing has committed");
    assert_eq!(front(&shell).2, Some(first));
    let shown = tab(ask(&mut shell, open("https://front.example/a?b=1", true)));
    assert!(shown.tab.active);
    assert_eq!(front(&shell).2, Some(shown.tab.id));
    assert_eq!(creates(&engine, shown.tab.id), 1);
    assert_eq!(
        listed(&mut shell),
        [first, behind.tab.id, shown.tab.id],
        "in the order they were opened"
    );
}

#[test]
fn only_whole_web_addresses_are_opened() {
    let (mut shell, engine, screen, _store) = browsed();
    let id = active_id(&screen);
    navigate_and_commit(&mut shell, id, "one.example");
    let calls = engine.calls().len();
    let long = format!(
        "https://example.com/{}",
        "a".repeat(zephium_core::navigation::MAX_URL_BYTES)
    );
    for url in [
        "",
        "weather tomorrow",
        "example.com",
        "about:blank",
        "javascript:alert(1)",
        "file:///C:/secret.txt",
        "data:text/html,x",
        "zephium://settings",
        "chrome-extension://abcdefghijklmnopabcdefghijklmnop/page.html",
        "https://person:secret@example.com/",
        "http://tauri.localhost/index.html",
        "http://ipc.localhost/",
        "http://zephium-media.localhost/x",
        "http://zephium-onboarding.localhost/onboarding.html",
        long.as_str(),
    ] {
        for act in [
            open(url, false),
            open(url, true),
            AgentTabAct::Visit(url.into()),
            AgentTabAct::Navigate(id, url.into()),
        ] {
            assert_eq!(
                ask(&mut shell, act),
                Err(AgentTabRefusal::Blocked),
                "{url:.60}"
            );
        }
    }
    assert_eq!(listed(&mut shell), [id]);
    assert_eq!(engine.calls().len(), calls);
    tab(ask(&mut shell, open("http://localhost:5173/", false)));
}

#[test]
fn a_search_goes_to_the_engine_the_person_chose_in_a_tab_behind() {
    let (mut shell, engine, screen, store) = browsed();
    let shown = active_id(&screen);
    navigate_and_commit(&mut shell, shown, "one.example");
    let before = (front(&shell), engine.last_layout());
    let set = |shell: &mut Shell, key: &str, value: &str| {
        let done = shell.operation_set_app_setting(key.into(), value.into());
        assert_ne!(done.outcome, OperationOutcome::Rejected);
    };
    let mut opened = vec![shown];
    let mut found = |shell: &mut Shell, query: &str| {
        let state = tab(ask(shell, search(query)));
        assert!(state.live && state.tab.loading && !state.tab.active);
        opened.push(state.tab.id);
        sent_to(&engine, state.tab.id)
    };

    let went = found(&mut shell, "tauri webview");
    assert!(
        went.contains("https://duckduckgo.com/?q=tauri+webview"),
        "{went}"
    );
    set(&mut shell, "search.engine", "google");
    // An address, a shortcut and a bang are words like any other.
    for (query, encoded) in [
        ("example.com", "example.com"),
        (
            "https://example.com/a?b=c",
            "https%3A%2F%2Fexample.com%2Fa%3Fb%3Dc",
        ),
        ("yt cats", "yt+cats"),
        ("!yt cats", "%21yt+cats"),
    ] {
        let went = found(&mut shell, query);
        let address = format!("https://www.google.com/search?q={encoded}");
        assert!(went.contains(&address), "{went}");
    }
    set(
        &mut shell,
        "search.custom-url",
        "https://find.example/?q={searchTerms}",
    );
    set(&mut shell, "search.engine", "custom");
    let went = found(&mut shell, "a&b");
    assert!(went.contains("https://find.example/?q=a%26b"), "{went}");

    assert_eq!(listed(&mut shell), opened);
    assert_eq!((front(&shell), engine.last_layout()), before);
    assert!(store.recorded_searches.lock().unwrap().is_empty());
}

#[test]
fn an_engine_that_can_is_asked_for_recent_results_only() {
    use zephium_core::search::{SearchAge, SearchEngine};
    let (mut shell, engine, _screen, _store) = browsed();
    for (kind, age, went) in [
        (
            SearchEngine::DuckDuckGo,
            SearchAge::Week,
            "https://duckduckgo.com/?q=cats&df=w",
        ),
        (
            SearchEngine::Google,
            SearchAge::Year,
            "https://www.google.com/search?q=cats&as_qdr=y",
        ),
        (
            SearchEngine::Bing,
            SearchAge::Day,
            "https://www.bing.com/search?q=cats",
        ),
    ] {
        shell.search.engine = kind;
        let act = AgentTabAct::Search {
            query: "cats".into(),
            since: Some(age),
        };
        let state = tab(ask(&mut shell, act));
        let sent = sent_to(&engine, state.tab.id);
        assert!(sent.split(' ').any(|part| part == went), "{sent}");
    }
}

#[test]
fn what_the_browser_never_sends_to_a_search_engine_an_agent_cannot_either() {
    let (mut shell, engine, screen, store) = browsed();
    let id = active_id(&screen);
    navigate_and_commit(&mut shell, id, "one.example");
    let calls = engine.calls().len();
    let long = "word ".repeat(4_000);
    for query in [
        "",
        "  ",
        "C:\\Users\\me\\secret.txt",
        "file:///C:/secret.txt",
        "https://person:secret@example.com/",
        "javascript:alert(1)",
        long.as_str(),
    ] {
        assert_eq!(
            ask(&mut shell, search(query)),
            Err(AgentTabRefusal::Blocked),
            "{query:.60}"
        );
    }
    // A custom engine that was never filled in, or is the browser itself.
    shell.search.engine = zephium_core::search::SearchEngine::Custom;
    for template in ["", "https://zephium-media.localhost/?q={searchTerms}"] {
        shell.search.custom_url = template.into();
        assert_eq!(
            ask(&mut shell, search("cats")),
            Err(AgentTabRefusal::Blocked),
            "{template}"
        );
    }
    assert_eq!(listed(&mut shell), [id]);
    assert_eq!(engine.calls().len(), calls);
    assert!(store.recorded_searches.lock().unwrap().is_empty());
}

#[test]
fn a_search_while_private_tabs_are_shown_is_an_ordinary_one_out_of_sight() {
    let (mut shell, engine, screen, _store) = browsed();
    let (profile, space, _) = front(&shell);
    let regular = active_id(&screen);
    navigate_and_commit(&mut shell, regular, "regular.example");
    shell.handle(Command::Run("window.newPrivate".into()));
    let private_space = front(&shell).1;
    let before = (front(&shell), engine.last_layout());

    let calls = engine.calls().len();
    assert_eq!(
        ask_in(
            &mut shell,
            AgentSpace::Pinned(private_space),
            search("cats")
        ),
        Err(AgentTabRefusal::NoSpace)
    );
    assert_eq!(engine.calls().len(), calls);

    let state = tab(ask(&mut shell, search("cats")));
    assert_eq!(state.storage_profile, profile);
    assert_eq!(
        shell.items.get(state.tab.id).unwrap().placement,
        today(space)
    );
    assert_eq!((front(&shell), engine.last_layout()), before);
}

#[test]
fn a_space_keeps_its_last_new_tab_and_closed_pages_can_be_reopened() {
    let (mut shell, _engine, screen, _store) = browsed();
    let home = front(&shell).1;
    let blank = active_id(&screen);
    assert_eq!(
        ask(&mut shell, AgentTabAct::Close(blank)),
        Err(AgentTabRefusal::LastTab)
    );
    navigate_and_commit(&mut shell, blank, "home.example");
    let studio = new_space(&mut shell, "Studio");
    let first = active_id(&screen);
    navigate_and_commit(&mut shell, first, "studio.example");
    let kept = page(&mut shell, &screen, "kept.example");
    shell
        .items
        .move_tab_to_root(kept, Placement::Favorites { space: studio }, None);
    switch(&mut shell, home);
    let pinned = AgentSpace::Pinned(studio);

    // An Essential ends its page and stays; an open tab goes to Recently
    // Closed, though its space is not on screen.
    let left = tabs(ask_in(&mut shell, pinned, AgentTabAct::Close(kept)));
    assert_eq!(left.tabs.len(), 2);
    assert!(left.tabs[0].discarded);
    assert_eq!(left.tabs[0].url.as_deref(), Some("https://kept.example/"));
    assert!(shell.recently_closed.is_empty());
    tabs(ask_in(&mut shell, pinned, AgentTabAct::Close(first)));
    assert_eq!(shell.recently_closed.len(), 1);
    assert_eq!(shell.recently_closed[0].space, studio);
    assert_eq!(shell.recently_closed[0].url, "https://studio.example/");
    assert_eq!(front(&shell).1, home);

    let blank = ItemId::from(7_002);
    assert!(shell.items.insert_tab(blank, today(studio)));
    assert_eq!(
        ask_in(&mut shell, pinned, AgentTabAct::Close(blank)),
        Err(AgentTabRefusal::LastTab)
    );

    let last_page = front(&shell).2.unwrap();
    let left = tabs(ask(&mut shell, AgentTabAct::Close(last_page)));
    assert_eq!(left.tabs.len(), 1, "closing the last page shows a New Tab");
    assert_eq!(left.tabs[0].url, None);
    assert_eq!(shell.recently_closed.len(), 2);
}

#[test]
fn a_search_the_person_never_saw_leaves_recently_closed_alone() {
    let (mut shell, _engine, screen, _store) = browsed();
    let home = front(&shell).1;
    let shown = active_id(&screen);
    navigate_and_commit(&mut shell, shown, "one.example");
    let mistake = page(&mut shell, &screen, "mistake.example");
    let _ = shell.close(mistake);
    let closed = |shell: &Shell| -> Vec<String> {
        let urls = shell.recently_closed.iter().map(|tab| tab.url.clone());
        urls.collect()
    };
    assert_eq!(closed(&shell), ["https://mistake.example/"]);
    let found = |shell: &mut Shell, query: &str| {
        let id = tab(ask(shell, search(query))).tab.id;
        navigate_and_commit(shell, id, &format!("https://results.example/{query}"));
        id
    };

    // In the space on screen, as often as the list is long.
    for _ in 0..zephium_core::session::MAX_RECENTLY_CLOSED_TABS {
        let cats = found(&mut shell, "cats");
        tabs(ask(&mut shell, AgentTabAct::Close(cats)));
    }
    // A page opened only to be read is no different.
    let visit = AgentTabAct::Visit("https://read.example/".into());
    let read = tab(ask(&mut shell, visit)).tab;
    assert!(!read.active);
    navigate_and_commit(&mut shell, read.id, "https://read.example/");
    tabs(ask(&mut shell, AgentTabAct::Close(read.id)));
    // And in one that is not.
    let cats = found(&mut shell, "cats");
    new_space(&mut shell, "Studio");
    let pinned = AgentSpace::Pinned(home);
    tabs(ask_in(&mut shell, pinned, AgentTabAct::Close(cats)));
    assert!(shell.items.tab(cats).is_none());
    assert_eq!(closed(&shell), ["https://mistake.example/"]);

    // One the person looked at is theirs to reopen, whoever closes it.
    switch(&mut shell, home);
    let kept = found(&mut shell, "dogs");
    shell.handle(Command::Activate(kept));
    tabs(ask(&mut shell, AgentTabAct::Close(kept)));
    assert_eq!(closed(&shell).len(), 2);
    assert!(closed(&shell)[1].contains("dogs"));
    // So is an address the agent opened.
    let opened = tab(ask(&mut shell, open("https://agent.example/", false)));
    navigate_and_commit(&mut shell, opened.tab.id, "https://agent.example/");
    tabs(ask(&mut shell, AgentTabAct::Close(opened.tab.id)));
    assert_eq!(closed(&shell).len(), 3);
}

#[test]
fn a_tab_opened_to_read_closes_wherever_its_page_and_the_person_went() {
    let (mut shell, _engine, screen, store) = browsed();
    let shown = active_id(&screen);
    navigate_and_commit(&mut shell, shown, "one.example");
    let pinned = AgentSpace::Pinned(front(&shell).1);
    let visit = |shell: &mut Shell| {
        let act = AgentTabAct::Visit("https://read.example/".into());
        let id = tab(ask_in(shell, pinned, act)).tab.id;
        navigate_and_commit(shell, id, "https://read.example/");
        id
    };

    // On a page no agent may see. A tab of the person's there stays theirs.
    let read = visit(&mut shell);
    let own = page(&mut shell, &screen, "two.example");
    for id in [read, own] {
        shell.handle(Command::Engine(EngineEvent::UrlChanged {
            id,
            url: "about:blank".into(),
        }));
        assert_eq!(
            shell.items.tab(id).unwrap().url.as_ref().unwrap().as_str(),
            "about:blank"
        );
        assert_eq!(
            ask_in(&mut shell, pinned, AgentTabAct::Ready(id)),
            Err(AgentTabRefusal::Blocked)
        );
    }
    tabs(ask_in(&mut shell, pinned, AgentTabAct::Close(read)));
    assert!(shell.items.tab(read).is_none());
    assert_eq!(
        ask_in(&mut shell, pinned, AgentTabAct::Close(own)),
        Err(AgentTabRefusal::Blocked)
    );
    assert!(shell.items.tab(own).is_some());

    // Saved with the session it would come back with nobody to close it.
    let read = visit(&mut shell);
    shell.persist();
    let saved = store.saved.lock().unwrap().clone().expect("a session save");
    assert!(saved.items.iter().all(|item| item.id != read));
    assert!(saved.items.iter().any(|item| item.id == shown));

    // In a profile the person has left.
    shell.handle_operation(Command::CreateProfile {
        name: "Work".into(),
        avatar: zephium_core::profiles::ProfileAvatar {
            style: zephium_core::profiles::ProfileAvatarStyle::Symbol,
            color: 2,
            symbol: 5,
            revision: 0,
        },
        photo: None,
        switch: false,
    });
    let work = shell.profiles.iter().find(|one| one.name == "Work");
    let work = work.expect("another profile").id;
    shell.handle_operation(Command::SwitchProfile(work));
    assert_eq!(front(&shell).0, work);
    assert_eq!(
        ask_in(&mut shell, pinned, AgentTabAct::Close(shown)),
        Err(AgentTabRefusal::NoSpace)
    );
    let _ = ask_in(&mut shell, pinned, AgentTabAct::Close(read));
    assert!(shell.items.tab(read).is_none());
    assert!(shell.items.tab(shown).is_some());
}

#[test]
fn history_and_reload_act_in_the_tab_named_and_say_when_there_is_none() {
    let (mut shell, engine, screen, _store) = browsed();
    let id = active_id(&screen);
    for act in [
        AgentTabAct::Back(id),
        AgentTabAct::Forward(id),
        AgentTabAct::Reload(id),
    ] {
        assert_eq!(ask(&mut shell, act), Err(AgentTabRefusal::NoHistory));
    }
    navigate_and_commit(&mut shell, id, "one.example");
    let other = page(&mut shell, &screen, "two.example");
    assert_eq!(
        ask(&mut shell, AgentTabAct::Back(id)),
        Err(AgentTabRefusal::NoHistory)
    );
    shell.items.set_nav_flags(id, true, true);

    let back = tab(ask(&mut shell, AgentTabAct::Back(id)));
    assert!(back.can_go_back && back.can_go_forward);
    tab(ask(&mut shell, AgentTabAct::Forward(id)));
    tab(ask(&mut shell, AgentTabAct::Reload(id)));

    let calls = engine.calls();
    for call in ["back", "forward", "reload"] {
        assert!(calls.contains(&format!("{call} {id}")), "{call}");
    }
    assert_eq!(front(&shell).2, Some(other));
}

#[test]
fn a_suspended_page_wakes_before_it_is_told_to_go_back() {
    let (mut shell, engine, screen, _store) = browsed();
    let id = active_id(&screen);
    navigate_and_commit(&mut shell, id, "one.example");
    page(&mut shell, &screen, "two.example");
    shell.items.set_nav_flags(id, true, false);
    shell.residency.dormant_min = Duration::ZERO;
    shell.handle(Command::Tick);
    assert!(shell.residency.dormant_sent.contains(&id));

    tab(ask(&mut shell, AgentTabAct::Back(id)));

    let calls = engine.calls();
    let woke = calls
        .iter()
        .rposition(|call| call.starts_with("dormant "))
        .unwrap();
    let back = calls
        .iter()
        .rposition(|call| *call == format!("back {id}"))
        .unwrap();
    assert!(!calls[woke].contains(&id.to_string()));
    assert!(woke < back);
}

#[test]
fn a_load_is_told_apart_from_the_one_before_it() {
    let (mut shell, _engine, screen, _store) = browsed();
    let id = active_id(&screen);
    navigate_and_commit(&mut shell, id, "one.example");
    let before = tab(ask(&mut shell, AgentTabAct::Ready(id)));
    assert!(!before.tab.loading && !before.failed);

    let asked = tab(ask(
        &mut shell,
        AgentTabAct::Navigate(id, "https://two.example/".into()),
    ));
    assert_eq!(asked.settled, before.settled);
    assert!(asked.tab.loading);
    assert_eq!(asked.tab.url.as_deref(), Some("https://one.example/"));
    commit_url(&mut shell, id, "https://two.example/");
    present_committed(&mut shell, id, "https://two.example/");
    let after = tab(ask(&mut shell, AgentTabAct::Ready(id)));
    assert!(after.settled > asked.settled);
    assert_eq!(after.tab.url.as_deref(), Some("https://two.example/"));

    // The same address again is still another load.
    let asked = tab(ask(&mut shell, AgentTabAct::Reload(id)));
    present_committed(&mut shell, id, "https://two.example/");
    let after = tab(ask(&mut shell, AgentTabAct::Ready(id)));
    assert!(after.settled > asked.settled);

    let asked = tab(ask(
        &mut shell,
        AgentTabAct::Navigate(id, "https://down.example/".into()),
    ));
    let request = shell.items.pending_navigation_request(id).unwrap();
    shell.handle(Command::Engine(EngineEvent::NavigationFailed {
        id,
        request,
    }));
    let after = tab(ask(&mut shell, AgentTabAct::Ready(id)));
    assert!(after.settled > asked.settled && !after.tab.loading);
}

#[test]
fn a_page_whose_commit_was_folded_into_its_finish_is_still_seen() {
    let (mut shell, _engine, screen, _store) = browsed();
    let first = active_id(&screen);
    navigate_and_commit(&mut shell, first, "one.example");
    let url = "http://localhost:5173/";
    let opened = tab(ask(&mut shell, open(url, false)));
    let id = opened.tab.id;
    let of = NavigationPresentationId::from_raw(77_001);

    // A quick page finishes before the shell is free to look: the bounded
    // queue keeps only the later of the two facts.
    commit_url(&mut shell, id, url);
    shell.handle(Command::Engine(presentation_ready(id, of, url)));
    let after = tab(ask(&mut shell, AgentTabAct::Ready(id)));
    assert!(!after.tab.loading && after.settled > opened.settled);

    // Told of both, it is still one page.
    let asked = tab(ask(&mut shell, AgentTabAct::Reload(id)));
    let again = NavigationPresentationId::from_raw(77_002);
    shell.handle(Command::Engine(presentation_pending(id, again, url)));
    let shown = tab(ask(&mut shell, AgentTabAct::Ready(id)));
    assert!(shown.settled > asked.settled);
    shell.handle(Command::Engine(presentation_ready(id, again, url)));
    let finished = tab(ask(&mut shell, AgentTabAct::Ready(id)));
    assert_eq!(finished.settled, shown.settled);

    // A reload folded the same way is another page at the same address.
    let last = NavigationPresentationId::from_raw(77_003);
    shell.handle(Command::Engine(presentation_ready(id, last, url)));
    let reloaded = tab(ask(&mut shell, AgentTabAct::Ready(id)));
    assert!(reloaded.settled > finished.settled);
}

#[test]
fn a_load_that_ends_with_its_page_gone_has_ended() {
    for end in ["not created", "crashed", "process exited"] {
        let (mut shell, _engine, screen, _store) = browsed();
        let first = active_id(&screen);
        navigate_and_commit(&mut shell, first, "one.example");
        let asked = tab(ask(&mut shell, open("https://two.example/", false)));
        let id = asked.tab.id;

        shell.handle(Command::Engine(match end {
            "not created" => EngineEvent::ViewCreationFailed { id },
            "crashed" => EngineEvent::Crashed { id },
            _ => EngineEvent::ProfileProcessExited {
                profile: asked.storage_profile,
                ids: vec![id],
            },
        }));

        let list = tabs(ask(&mut shell, AgentTabAct::List));
        let gone = list.tabs.iter().find(|tab| tab.id == id).unwrap();
        assert!(!gone.loading, "{end}");
        let scope = shell.outside_agent.settled(id);
        assert!(scope > asked.settled, "{end}");
    }
}

#[test]
fn a_full_browser_opens_nothing_and_leaves_nothing_behind() {
    let (mut shell, _engine, screen, _store) = browsed();
    let first = active_id(&screen);
    navigate_and_commit(&mut shell, first, "p0.example");
    for n in 1..LIVE_VIEW_ABSOLUTE_LIMIT {
        page(&mut shell, &screen, &format!("p{n}.example"));
    }
    let before = listed(&mut shell);
    assert_eq!(before.len(), LIVE_VIEW_ABSOLUTE_LIMIT);

    for focus in [false, true] {
        assert_eq!(
            ask(&mut shell, open("https://more.example/", focus)),
            Err(AgentTabRefusal::Busy)
        );
    }
    assert_eq!(ask(&mut shell, search("cats")), Err(AgentTabRefusal::Busy));
    assert_eq!(listed(&mut shell), before);
    assert!(shell.recently_closed.is_empty());
}

#[test]
fn an_engine_that_refuses_is_said_so_and_leaves_no_dead_tab() {
    let (mut shell, engine, screen, _store) = browsed();
    let first = active_id(&screen);
    navigate_and_commit(&mut shell, first, "one.example");
    engine
        .reject_navigation_dispatch
        .store(true, std::sync::atomic::Ordering::Release);
    assert_eq!(
        ask(
            &mut shell,
            AgentTabAct::Navigate(first, "https://two.example/".into())
        ),
        Err(AgentTabRefusal::Unavailable)
    );
    assert!(shell.items.pending_navigation_request(first).is_none());
}

#[test]
fn the_page_in_the_work_pane_is_not_the_agents_to_see() {
    let (mut shell, _engine, screen, _store) = browsed();
    let shown = active_id(&screen);
    navigate_and_commit(&mut shell, shown, "work.example");
    let other = page(&mut shell, &screen, "other.example");
    shell.handle(Command::ShowBrowserPage(Some(crate::BrowserPage::Work)));
    shell.handle(Command::WorkPaneShow {
        target: crate::api::WorkPaneTarget::Tab(shown),
        rect: Rect::new(300.0, 120.0, 720.0, 560.0),
    });
    assert!(shell.work_pane_shows(shown));

    assert_eq!(listed(&mut shell), [other]);
    for act in acts_on(shown) {
        assert_eq!(ask(&mut shell, act), Err(AgentTabRefusal::NotFound));
    }
    assert!(shell.work_pane_shows(shown));
}

#[test]
fn nothing_is_answered_from_a_browser_that_has_not_started() {
    let (mut shell, engine, _screen) = setup();
    for act in [
        AgentTabAct::List,
        open("https://a.example/", true),
        search("cats"),
    ] {
        assert_eq!(ask(&mut shell, act), Err(AgentTabRefusal::Unavailable));
    }
    assert!(!engine
        .calls()
        .iter()
        .any(|call| call.starts_with("create ")));
}

#[test]
fn addresses_and_titles_stay_out_of_anything_printed() {
    let secret = "https://site.example/reset?token=abc";
    let printed = format!(
        "{:?} {:?} {:?} {:?}",
        open(secret, true),
        search(secret),
        AgentTabAct::Navigate(ItemId::from(1), secret.into()),
        AgentTab {
            id: ItemId::from(1),
            title: "Reset abc".into(),
            url: Some(secret.into()),
            active: true,
            loading: false,
            discarded: false,
        }
    );
    assert!(!printed.contains("abc") && !printed.contains("site.example"));
    assert!(printed.contains("Navigate"));
}

#[test]
fn the_handle_answers_from_the_running_shell_and_after_it_ended() {
    let (handle, _profile, space, first) = started(Arc::new(FakeStore::default()));
    let list = tabs(block_on(
        handle.agent_tabs(AgentSpace::Active, AgentTabAct::List),
    ));
    assert_eq!(list.space, space);
    assert_eq!(list.tabs.len(), 1);
    assert_eq!(list.tabs[0].id, first);
    let opened = tab(block_on(handle.agent_tabs(
        AgentSpace::Pinned(space),
        open("https://a.example/", false),
    )));
    assert!(opened.tab.loading);

    handle.shutdown().recv().unwrap();
    assert_eq!(
        block_on(handle.agent_tabs(AgentSpace::Active, AgentTabAct::List)),
        Err(AgentTabRefusal::Unavailable)
    );
}
