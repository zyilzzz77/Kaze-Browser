use super::*;

const NOW: u64 = 1_800_000_000;

fn file() -> (tempfile::TempDir, ConnectionFile) {
    let directory = tempfile::tempdir().unwrap();
    let file = ConnectionFile::of(directory.path());
    (directory, file)
}

/// A file of a server that listens on `port`, and its token.
fn listening(port: u16) -> (tempfile::TempDir, ConnectionFile, Token) {
    let (directory, file) = file();
    let (record, ()) = file
        .edit_or_create(|record| {
            record.listen(port, false);
            record.turn(true);
        })
        .unwrap();
    let token = record.manual().unwrap();
    (directory, file, token)
}

fn web(id: &str) -> Grant {
    Grant {
        id: id.into(),
        name: Some("Web app".into()),
        hash: TokenHash::of(&Token::generate().unwrap()),
    }
}

#[test]
fn a_kept_connection_reads_back_and_the_tokens_are_sealed() {
    let (directory, file, token) = listening(47831);
    let connection = file.connection(None).unwrap();
    assert_eq!(connection.url, "http://127.0.0.1:47831/mcp");
    assert_eq!(connection.token.expose(), token.expose());
    let (_, added) = file.edit(|r| r.connect("codex", "Codex", NOW)).unwrap();
    assert_eq!(added, Ok(true));
    let codex = file.connection(Some("codex")).unwrap().token;
    assert_ne!(codex.expose(), token.expose());
    let folder = directory.path().join(DIRECTORY);
    let text = std::fs::read_to_string(folder.join(NAME)).unwrap();
    for token in [&token, &codex] {
        assert!(!text.contains(token.expose().trim_start_matches("zph_mcp_")));
    }
    // Nothing is left of the writing.
    assert_eq!(std::fs::read_dir(folder).unwrap().count(), 1);
}

#[test]
fn looking_creates_nothing() {
    let (directory, file) = file();
    assert_eq!(file.read().err(), Some(Trouble::Missing));
    assert_eq!(file.connection(None).err(), Some(Problem::Disabled));
    let app = file.connection(Some("codex")).err();
    assert_eq!(app, Some(Problem::Disconnected));
    assert!(!file.may_start());
    let edited = file.edit(|record| record.turn(false));
    assert_eq!(edited.err(), Some(Trouble::Missing));
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
}

#[test]
fn a_file_from_before_apps_could_be_connected_still_reads() {
    let (_directory, file, token) = listening(20000);
    let old = serde_json::json!({
        "version": 1, "enabled": true, "port": 20000, "token": sealed(&token).unwrap(),
    });
    std::fs::write(&file.path, old.to_string()).unwrap();
    let connection = file.connection(None).unwrap();
    assert_eq!(connection.token.expose(), token.expose());
    assert!(file.may_start(), "on unless the person says otherwise");
    assert!(file.read().unwrap().apps.is_empty());
}

#[test]
fn the_apps_outlast_every_other_change() {
    let (_directory, file, old) = listening(47831);
    file.edit(|r| r.connect("codex", "Codex", NOW))
        .unwrap()
        .1
        .unwrap();
    file.edit(|r| r.keep(&web("web-a"), NOW))
        .unwrap()
        .1
        .unwrap();
    let codex = file.connection(Some("codex")).unwrap().token;
    file.edit(|record| record.listen(20000, false)).unwrap();
    file.edit(|record| record.set_auto_start(false)).unwrap();
    let new = Token::generate().unwrap();
    file.renew(20000, &new).unwrap();
    assert!(!file.may_start());
    file.edit(|record| record.turn(false)).unwrap();
    for app in [None, Some("codex")] {
        assert_eq!(file.connection(app).err(), Some(Problem::Disabled));
    }
    file.edit(|record| record.turn(true)).unwrap();
    let record = file.read().unwrap();
    let ids: Vec<_> = record.apps.iter().map(|app| app.id.as_str()).collect();
    assert_eq!(ids, ["codex", "web-a"]);
    let same = file.connection(Some("codex")).unwrap();
    assert_eq!(same.token.expose(), codex.expose());
    assert_eq!(same.url, address(20000));
    let manual = file.connection(None).unwrap().token;
    assert_eq!(manual.expose(), new.expose());
    assert_ne!(manual.expose(), old.expose());
}

#[test]
fn an_app_nobody_connected_is_disconnected_whatever_else_is_true() {
    let (_directory, file, _) = listening(47831);
    file.edit(|r| r.keep(&web("web-a"), NOW))
        .unwrap()
        .1
        .unwrap();
    // One by address has a token of its own and no bridge.
    for app in ["codex", "web-a", "manual"] {
        let problem = file.connection(Some(app)).err();
        assert_eq!(problem, Some(Problem::Disconnected), "{app}");
    }
    file.edit(|r| r.connect("codex", "Codex", NOW))
        .unwrap()
        .1
        .unwrap();
    assert!(file.connection(Some("codex")).is_ok());
    assert!(file.edit(|record| record.remove("codex")).unwrap().1);
    assert!(!file.edit(|record| record.remove("codex")).unwrap().1);
    file.edit(|record| record.turn(false)).unwrap();
    let problem = file.connection(Some("codex")).err();
    assert_eq!(problem, Some(Problem::Disconnected));
}

#[test]
fn a_connected_app_keeps_its_token_until_that_is_broken() {
    let (_directory, file, _) = listening(47831);
    let connect = || file.edit(|r| r.connect("codex", "Codex", NOW)).unwrap().1;
    assert_eq!(connect(), Ok(true));
    let first = file.connection(Some("codex")).unwrap().token;
    assert_eq!(connect(), Ok(false));
    let same = file.connection(Some("codex")).unwrap().token;
    assert_eq!(same.expose(), first.expose());
    let foreign = protect_current_user(first.expose().as_bytes(), b"another purpose").unwrap();
    file.edit(|record| record.apps[0].sealed = Some(STANDARD.encode(foreign.as_bytes())))
        .unwrap();
    let problem = file.connection(Some("codex")).err();
    assert_eq!(problem, Some(Problem::Unreadable));
    assert_eq!(connect(), Ok(true));
    let new = file.connection(Some("codex")).unwrap().token;
    assert_ne!(new.expose(), first.expose());
    assert_eq!(file.read().unwrap().apps.len(), 1);
}

#[test]
fn there_is_room_for_32_apps_and_the_file_stays_readable() {
    let (_directory, file, _) = listening(47831);
    let (_, results) = file
        .edit(|record| {
            (0..MAX_APPS + 1)
                .map(|i| record.connect(&format!("app-{i}"), &"\u{1F600}".repeat(90), NOW))
                .collect::<Vec<_>>()
        })
        .unwrap();
    assert_eq!(results[MAX_APPS - 1], Ok(true));
    assert_eq!(results[MAX_APPS], Err(NotAdded::TooMany));
    assert_eq!(file.read().unwrap().apps.len(), MAX_APPS);
    let (_, late) = file.edit(|r| r.keep(&web("web-late"), NOW)).unwrap();
    assert_eq!(late, Err(NotAdded::TooMany));
    // One that is there already can always be connected again.
    let again = file.edit(|r| r.connect("app-0", "App", NOW)).unwrap().1;
    assert_eq!(again, Ok(false));
}

#[test]
fn a_damaged_entry_lets_nobody_in_and_spares_the_others() {
    let (_directory, file, _) = listening(47831);
    file.edit(|r| r.connect("codex", "Codex", NOW))
        .unwrap()
        .1
        .unwrap();
    let (record, ()) = file
        .edit(|record| {
            let good = record.apps[0].clone();
            let mut add = |change: fn(&mut AppRecord)| {
                let mut bad = good.clone();
                bad.id = format!("bad-{}", record.apps.len());
                change(&mut bad);
                record.apps.push(bad);
            };
            add(|app| app.id = MANUAL.into());
            add(|app| app.id = "Not An Id".into());
            add(|app| app.id = "codex".into());
            add(|app| app.name = String::new());
            add(|app| app.hash = "short".into());
        })
        .unwrap();
    assert_eq!(record.apps.len(), 6);
    let read = file.read().unwrap();
    assert_eq!(read.apps.len(), 1);
    let grants = Record::grants(&read.manual().unwrap(), &read.apps);
    let ids: Vec<_> = grants.iter().map(|grant| grant.id.as_str()).collect();
    assert_eq!(ids, [MANUAL, "codex"]);
    assert_eq!(grants[0].name, None);
}

#[test]
fn use_is_written_down_once_a_day_and_a_quiet_month_ends_it() {
    let (_directory, file, _) = listening(47831);
    file.edit(|record| {
        record.connect("codex", "Codex", NOW).unwrap();
        record.keep(&web("web-used"), NOW).unwrap();
        record.keep(&web("web-idle"), NOW).unwrap();
    })
    .unwrap();
    let tidy = |seen: &[(&str, u64)], now| {
        let seen = seen
            .iter()
            .map(|(id, at)| ((*id).to_owned(), *at))
            .collect();
        file.edit(|record| record.tidy(&seen, now)).unwrap().0
    };
    let last = |record: &Record, id: &str| {
        let app = record.apps.iter().find(|app| app.id == id);
        app.map(|app| app.last_used)
    };
    let hour = 60 * 60;
    let record = tidy(&[("web-used", NOW + hour)], NOW + hour);
    assert_eq!(last(&record, "web-used"), Some(Some(NOW + hour)));
    let record = tidy(&[("web-used", NOW + 5 * hour)], NOW + 5 * hour);
    assert_eq!(last(&record, "web-used"), Some(Some(NOW + hour)));
    let day = NOW + hour + DAY;
    let record = tidy(&[("web-used", day)], day);
    assert_eq!(last(&record, "web-used"), Some(Some(day)));
    let month = NOW + FORGOTTEN_AFTER;
    assert!(last(&tidy(&[], month - 1), "web-idle").is_some());
    // A clock that was set back forgets nobody.
    assert_eq!(tidy(&[], NOW - 5 * DAY).apps.len(), 3);
    let record = tidy(&[], month);
    assert!(last(&record, "web-idle").is_none());
    assert!(last(&record, "web-used").is_some());
    let record = tidy(&[], NOW + 100 * DAY);
    let ids: Vec<_> = record.apps.iter().map(|app| app.id.as_str()).collect();
    assert_eq!(
        ids,
        ["codex"],
        "a connected app stays until it is taken out"
    );
}

#[test]
fn a_damaged_file_is_unreadable_and_a_new_token_repairs_it() {
    let (_directory, file, token) = listening(47831);
    let other = protect_current_user(token.expose().as_bytes(), b"another purpose").unwrap();
    let short = protect_current_user(b"zph_mcp_short", PURPOSE).unwrap();
    let record = |version: u32, token: &[u8]| {
        serde_json::json!({
            "version": version, "enabled": true, "port": 47831, "token": STANDARD.encode(token)
        })
        .to_string()
    };
    let good = protect_current_user(token.expose().as_bytes(), PURPOSE).unwrap();
    for text in [
        String::new(),
        "{".into(),
        "[]".into(),
        r#"{"version":1,"enabled":true,"port":47831,"token":"%%"}"#.into(),
        r#"{"version":1,"enabled":true,"port":190000,"token":""}"#.into(),
        record(2, good.as_bytes()),
        record(1, other.as_bytes()),
        record(1, short.as_bytes()),
        record(1, token.expose().as_bytes()),
        " ".repeat(MAX_BYTES as usize + 1),
    ] {
        std::fs::write(&file.path, &text).unwrap();
        let manual = file.read().and_then(|record| record.manual());
        assert_eq!(manual.err(), Some(Trouble::Unreadable), "{text:.60}");
        assert_eq!(file.connection(None).err(), Some(Problem::Unreadable));
    }
    file.renew(47831, &token).unwrap();
    file.edit(|record| record.turn(true)).unwrap();
    assert!(file.connection(None).is_ok());
}

#[test]
fn a_port_the_server_never_uses_is_not_followed() {
    let (_directory, file, _) = listening(80);
    assert_eq!(file.connection(None).err(), Some(Problem::Unreadable));
}

#[test]
fn an_agent_may_start_zephium_only_while_both_switches_are_on() {
    let (_directory, file, _) = listening(47831);
    assert!(file.may_start());
    file.edit(|record| record.set_auto_start(false)).unwrap();
    assert!(!file.may_start());
    file.edit(|record| {
        record.set_auto_start(true);
        record.turn(false);
    })
    .unwrap();
    assert!(!file.may_start());
}
