use super::*;

use zephium_core::cloud::{CloudNode, CloudSpace};

fn tab(url: &str) -> CloudNode {
    CloudNode::Tab {
        url: url.into(),
        title: "Kept".into(),
    }
}

fn space(name: &str, essentials: &[CloudNode], pinned: &[CloudNode]) -> CloudSpace {
    CloudSpace {
        // The first profile, by the name it had on another computer.
        profile: "Old computer".into(),
        main: true,
        name: name.into(),
        look: Default::default(),
        essentials: essentials.to_vec(),
        pinned: pinned.to_vec(),
    }
}

fn visits(shell: &mut Shell, screen: &Screen, url: &str) -> usize {
    let seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (count, view) = (seen.clone(), screen.clone());
    shell.emit = Box::new(move |projection| {
        if matches!(projection, Projection::PageVisited) {
            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        apply_projection(&mut view.lock().unwrap(), projection);
    });
    let id = active_id(screen);
    navigate_and_commit(shell, id, url);
    seen.load(std::sync::atomic::Ordering::Relaxed)
}

#[test]
fn a_page_of_a_private_window_never_asks_for_a_backup_and_is_in_none() {
    let (mut shell, _engine, screen) = setup();
    shell.handle(Command::Bootstrap);
    assert_eq!(visits(&mut shell, &screen, "https://open.example/"), 1);
    let before = shell.cloud_places();
    shell.handle(Command::Run("window.newPrivate".into()));
    assert!(shell.private_shown());
    assert_eq!(visits(&mut shell, &screen, "https://secret.example/"), 0);
    assert_eq!(shell.cloud_places(), before);
    assert!(!format!("{:?}", shell.cloud_places()).contains("secret.example"));
}

#[test]
fn spaces_come_back_with_their_folders_and_only_what_is_missing_is_added() {
    let (mut shell, _engine, screen) = setup();
    shell.handle(Command::Bootstrap);
    let front = active_id(&screen);
    let here = shell.cloud_places()[0].space.name.clone();
    let folder = CloudNode::Folder {
        name: "Work".into(),
        children: vec![tab("https://a.example/"), tab("https://b.example/")],
    };
    let backup = [
        space(
            &here,
            &[tab("https://mail.example/")],
            std::slice::from_ref(&folder),
        ),
        space("Travel", &[], &[tab("https://maps.example/")]),
    ];
    // Three tabs, a tab and a Space.
    assert_eq!(shell.restore_cloud_spaces(&backup, false).added, 5);
    let places = shell.cloud_places();
    assert_eq!(places.len(), 2);
    assert_eq!(places[0].space.essentials, [tab("https://mail.example/")]);
    assert_eq!(places[0].space.pinned, [folder]);
    assert_eq!(places[1].space.name, "Travel");
    assert_ne!(places[0].storage, places[1].storage);
    // The window goes on showing what it showed, and again adds nothing.
    assert_eq!(active_id(&screen), front);
    assert_eq!(shell.restore_cloud_spaces(&backup, false).added, 0);
    assert_eq!(shell.cloud_places(), places);
}

#[test]
fn a_replaced_space_keeps_its_other_pages_as_open_tabs() {
    let (mut shell, _engine, _screen) = setup();
    shell.handle(Command::Bootstrap);
    let here = shell.cloud_places()[0].clone();
    let old = [
        CloudNode::Folder {
            name: "Old".into(),
            children: vec![tab("https://old.example/")],
        },
        tab("https://both.example/"),
    ];
    shell.restore_cloud_spaces(&[space(&here.space.name, &[], &old)], false);
    let wanted = [tab("https://both.example/"), tab("https://new.example/")];
    assert_eq!(
        shell
            .restore_cloud_spaces(&[space(&here.space.name, &[], &wanted)], true)
            .added,
        1
    );
    assert_eq!(shell.cloud_places()[0].space.pinned, wanted);
    let today = shell.items.roots(Placement::Space {
        space: here.space_id,
        section: SpaceSection::Today,
    });
    assert!(today.iter().any(|id| shell
        .items
        .tab(*id)
        .and_then(|tab| tab.url.as_ref())
        .is_some_and(|url| url.as_str() == "https://old.example/")));
    // Other Spaces are left as they are, and none is deleted.
    shell.restore_cloud_spaces(&[space("Second", &[], &[])], true);
    shell.restore_cloud_spaces(&[space(&here.space.name, &[], &[])], true);
    assert_eq!(shell.cloud_places().len(), 2);
}

#[test]
fn a_backup_cannot_bring_in_what_a_page_may_not_open() {
    let (mut shell, _engine, _screen) = setup();
    shell.handle(Command::Bootstrap);
    let here = shell.cloud_places()[0].space.name.clone();
    let mut deep = tab("https://deep.example/");
    for at in 0..200 {
        deep = CloudNode::Folder {
            name: format!("{at}"),
            children: vec![deep],
        };
    }
    let odd = [
        tab("javascript:alert(1)"),
        tab("file:///C:/secret.txt"),
        tab("not an address"),
        deep,
    ];
    assert_eq!(
        shell
            .restore_cloud_spaces(&[space(&here, &odd, &odd), space(" ", &[], &[])], false)
            .added,
        0
    );
    let kept = format!("{:?}", shell.cloud_places());
    for refused in ["javascript", "secret.txt", "deep.example"] {
        assert!(!kept.contains(refused), "{refused}");
    }
}

#[test]
fn profiles_with_spaces_of_one_name_are_never_put_together() {
    let (mut shell, _engine, screen) = setup();
    shell.handle(Command::Bootstrap);
    let front = active_id(&screen);
    let here = shell.cloud_places()[0].clone();
    let name = here.space.name.clone();
    let of = |profile: &str, main: bool| CloudSpace {
        profile: profile.into(),
        main,
        ..space(&name, &[], &[tab(&format!("https://{profile}.example/"))])
    };
    // Its own first profile, two others, and one of those with two Spaces of
    // the same name.
    let backup = [
        of("own", true),
        of("job", false),
        of("club", false),
        of("job", false),
    ];
    let first = shell.restore_cloud_spaces(&backup, true);
    assert_eq!(first.storages[0], Some(here.storage));
    let storages: std::collections::HashSet<_> = first
        .storages
        .iter()
        .map(|storage| storage.unwrap())
        .collect();
    assert_eq!(storages.len(), 4);
    let places = shell.cloud_places();
    for (wanted, storage) in backup.iter().zip(&first.storages) {
        let place = places
            .iter()
            .find(|place| Some(place.storage) == *storage)
            .unwrap();
        assert_eq!(place.space.pinned, wanted.pinned);
        assert_eq!(place.space.name, name);
        assert!(wanted.main || place.space.profile == wanted.profile);
    }
    // Again it finds the same ones, and the window shows what it showed.
    let again = shell.restore_cloud_spaces(&backup, true);
    assert_eq!((again.added, &again.storages), (0, &first.storages));
    assert_eq!(shell.cloud_places().len(), places.len());
    assert_eq!(active_id(&screen), front);

    // Where another profile of the backup has the first one's name, that one
    // is it.
    let named = [
        of("own", true),
        CloudSpace {
            profile: here.space.profile.clone(),
            ..of("other", false)
        },
    ];
    let named = shell.restore_cloud_spaces(&named, false);
    assert_eq!(named.storages[1], Some(here.storage));
    assert_ne!(named.storages[0], named.storages[1]);
}

#[test]
fn closing_cloud_callback_removes_only_the_oauth_tab_and_tolerates_manual_close() {
    let (mut shell, _engine, screen) = setup();
    shell.handle(Command::Bootstrap);
    let initial = active_id(&screen);
    navigate_and_commit(&mut shell, initial, "https://docs.example/");

    // Sign-in opens its own tab, then redirects to loopback and closes cleanly.
    shell.handle(Command::OpenCloudSignIn {
        url: "https://accounts.google.com/o/oauth2/v2/auth?redirect_uri=http%3A%2F%2F127.0.0.1%3A54123".into(),
        port: 54123,
    });
    let oauth_tab = active_id(&screen);
    assert_ne!(oauth_tab, initial);
    navigate_and_commit(
        &mut shell,
        oauth_tab,
        "http://127.0.0.1:54123/?state=abc&code=xyz",
    );
    // Another port never closes this session's tab.
    shell.handle(Command::CloseCloudSignIn(59999));
    assert_eq!(active_id(&screen), oauth_tab);

    shell.handle(Command::CloseCloudSignIn(54123));
    assert_eq!(active_id(&screen), initial);
    assert!(shell.items.tab(oauth_tab).is_none());
    assert!(shell.recently_closed.is_empty());

    // Calling again after manual close is a harmless no-op.
    shell.handle(Command::CloseCloudSignIn(54123));
    assert_eq!(active_id(&screen), initial);

    // If the person navigated that tab to an unrelated site, it is never closed.
    shell.handle(Command::OpenCloudSignIn {
        url: "https://accounts.google.com/o/oauth2/v2/auth?redirect_uri=http%3A%2F%2F127.0.0.1%3A54124".into(),
        port: 54124,
    });
    let repurposed = active_id(&screen);
    navigate_and_commit(&mut shell, repurposed, "https://unrelated.example/");
    shell.handle(Command::CloseCloudSignIn(54124));
    assert!(shell.items.tab(repurposed).is_some());
}
