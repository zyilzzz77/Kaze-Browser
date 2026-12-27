use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::{
    canonical, guarded, Category, Entry, Fingerprint, Gate, Outcome, Snapshots, SyncDiff,
    SyncedState, COOLDOWN,
};

fn synced(now: &BTreeMap<Category, Fingerprint>) -> SyncedState {
    SyncedState {
        categories: now.clone(),
        ..SyncedState::default()
    }
}

fn state(bookmarks: u64, logins: u64) -> BTreeMap<Category, Fingerprint> {
    BTreeMap::from([
        (
            Category::Bookmarks,
            Fingerprint::of(&json!({ "count": bookmarks }), bookmarks),
        ),
        (
            Category::Passwords,
            Fingerprint::of(&json!({ "count": logins }), logins),
        ),
    ])
}

#[test]
fn the_order_a_map_is_kept_in_changes_nothing() {
    let one: serde_json::Value =
        serde_json::from_str(r#"{"b":[1,{"y":1,"x":"\u00e9\n"}],"a":null}"#).unwrap();
    let other: serde_json::Value =
        serde_json::from_str(r#"{"a":null,"b":[1,{"x":"é\n","y":1}]}"#).unwrap();
    assert_eq!(canonical(&one), canonical(&other));
    assert_eq!(
        String::from_utf8(canonical(&one)).unwrap(),
        "{\"a\":null,\"b\":[1,{\"x\":\"é\\n\",\"y\":1}]}"
    );
    // The order of a list is content.
    assert_ne!(canonical(&json!([1, 2])), canonical(&json!([2, 1])));
}

#[test]
fn the_same_content_is_no_change_and_one_more_changes_its_category_only() {
    let before = state(3, 5);
    let same = SyncDiff::between(&synced(&before), &state(3, 5));
    assert!(!same.has_changes());
    let more = SyncDiff::between(&synced(&before), &state(4, 5));
    assert_eq!(more.changed, [Category::Bookmarks]);
    assert_eq!(more.added, BTreeMap::from([(Category::Bookmarks, 1)]));
    let fewer = SyncDiff::between(&synced(&before), &state(3, 3));
    assert_eq!(fewer.added, BTreeMap::from([(Category::Passwords, -2)]));
    // A category that is not looked at is not missed.
    let mut without = state(3, 9);
    without.remove(&Category::Passwords);
    assert!(!SyncDiff::between(&synced(&before), &without).has_changes());
}

#[test]
fn an_empty_computer_does_not_replace_what_the_backup_holds() {
    let remote = |items| {
        BTreeMap::from([
            (
                Category::Bookmarks,
                Entry {
                    items,
                    ..Entry::default()
                },
            ),
            (
                Category::Passwords,
                Entry {
                    items,
                    ..Entry::default()
                },
            ),
        ])
    };
    assert_eq!(
        guarded(&state(0, 0), &remote(12)),
        [Category::Bookmarks, Category::Passwords]
    );
    assert_eq!(guarded(&state(1, 0), &remote(12)), [Category::Passwords]);
    assert!(guarded(&state(0, 0), &remote(0)).is_empty());
    assert!(guarded(&state(0, 0), &BTreeMap::new()).is_empty());
}

#[test]
fn many_pages_at_once_make_one_backup() {
    let (gate, now) = (Gate::default(), Instant::now());
    let running = gate.automatic(now).unwrap();
    for _ in 0..50 {
        assert!(gate.automatic(now).is_none());
    }
    assert!(gate.asked().is_none());
    running.finish(Outcome::Settled, now);
    // Not again for a minute, unless the person asks.
    assert!(gate
        .automatic(now + COOLDOWN - Duration::from_millis(1))
        .is_none());
    drop(gate.asked().unwrap());
    assert!(gate.automatic(now + COOLDOWN).is_some());
}

#[test]
fn failures_wait_longer_each_time_and_a_success_ends_it() {
    let (gate, mut now) = (Gate::default(), Instant::now());
    let mut waits = Vec::new();
    for _ in 0..8 {
        gate.asked().unwrap().finish(Outcome::Failed, now);
        let from = now;
        while gate.automatic(now).is_none() {
            now += Duration::from_secs(60);
        }
        waits.push((now - from).as_secs() / 60);
    }
    assert_eq!(waits, [2, 4, 8, 16, 32, 60, 60, 60]);
    gate.asked().unwrap().finish(Outcome::Settled, now);
    assert!(gate.automatic(now + COOLDOWN).is_some());
}

#[test]
fn five_snapshots_stay_and_a_half_written_one_does_not_count() {
    let folder = tempfile::tempdir().unwrap();
    let kept = Snapshots::new(folder.path().join("backups"));
    std::fs::create_dir_all(folder.path().join("backups/.pre-cloud-import-99")).unwrap();
    for at in 1..=7 {
        let path = kept
            .keep(at, &[(Category::Bookmarks, format!("{at}").into_bytes())])
            .unwrap();
        assert_eq!(
            std::fs::read(path.join("bookmarks.json")).unwrap(),
            format!("{at}").into_bytes()
        );
    }
    let names: Vec<_> = kept
        .list()
        .into_iter()
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        [7, 6, 5, 4, 3].map(|at| format!("pre-cloud-import-{at}"))
    );
}
