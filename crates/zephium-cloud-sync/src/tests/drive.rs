use serde_json::json;

use crate::google::Google;
use crate::{
    folder_name, version_of, Backup, Category, CloudError, Layout, Manifest, Payload, Step, Target,
};

const VERSION: &str = "1.0.8";
const ROOT: &str = "Backup Settingan Kaze Version (1.0.8)";
const LEGACY_ROOT: &str = "Backup Settingan Zephium Version (1.0.8)";

fn target() -> Target<'static> {
    Target {
        version: VERSION,
        device: "PC",
        saved_at: 500,
    }
}

fn payload(category: Category, text: &str, items: u64) -> Payload {
    Payload {
        category,
        bytes: text.as_bytes().to_vec().into(),
        items,
    }
}

#[test]
fn the_folder_is_named_exactly_so() {
    assert_eq!(folder_name(VERSION), ROOT);
    assert_eq!(version_of(ROOT), Some(VERSION));
    assert_eq!(version_of(LEGACY_ROOT), Some(VERSION));
    for other in [
        "Backup Settingan Kaze Version ()",
        "Backup Settingan Kaze Version (1) (2)",
        "Backup Settingan Zephium Version ()",
        "Backup Settingan Zephium Version (1) (2)",
        "backup settingan kaze version (1.0.8)",
        "backup settingan zephium version (1.0.8)",
        "Something else",
    ] {
        assert_eq!(version_of(other), None, "{other}");
    }
}

#[tokio::test]
async fn six_folders_and_a_manifest_are_made_once() {
    let google = Google::start().await;
    assert_eq!(
        Layout::find(&google.http, "t", VERSION).await.unwrap(),
        None
    );
    google.asked();
    let mut first = Layout::ensure(&google.http, "t", VERSION).await.unwrap();
    // Creating a fresh version folder only checks root once, creates root + 6
    // subfolders, and never queries files inside brand-new empty folders.
    let initial_calls = google.asked();
    assert_eq!(initial_calls.len(), 8, "{initial_calls:?}");
    first
        .push(
            &google.http,
            "t",
            &target(),
            Manifest::default(),
            &[payload(Category::Bookmarks, "[1]", 1)],
            |_| {},
        )
        .await
        .unwrap();
    for folder in [
        "bookmarks",
        "passwords",
        "settings",
        "spaces",
        "adblock",
        "extensions",
    ] {
        assert!(google.at(&format!("{ROOT}/{folder}")).is_some(), "{folder}");
    }
    assert_eq!(
        google
            .at(&format!("{ROOT}/bookmarks/bookmarks.json"))
            .unwrap(),
        b"[1]"
    );
    let files = google.state.lock().unwrap().files.len();
    assert_eq!(files, 1 + 6 + 2);
    // Signed in again, or on another computer, the same are found.
    let again = Layout::ensure(&google.http, "t", VERSION).await.unwrap();
    assert_eq!(again, first);
    assert_eq!(google.state.lock().unwrap().files.len(), files);
}

#[tokio::test]
async fn a_change_writes_its_category_and_the_manifest_and_nothing_else() {
    let google = Google::start().await;
    let mut layout = Layout::ensure(&google.http, "t", VERSION).await.unwrap();
    let all = [
        payload(Category::Bookmarks, "[1]", 1),
        payload(Category::Settings, "{}", 9),
    ];
    let manifest = layout
        .push(
            &google.http,
            "t",
            &target(),
            Manifest::default(),
            &all,
            |_| {},
        )
        .await
        .unwrap();
    google.asked();
    let mut steps = Vec::new();
    let next = layout
        .push(
            &google.http,
            "t",
            &target(),
            manifest,
            &[payload(Category::Bookmarks, "[1,2]", 2)],
            |step| steps.push(step),
        )
        .await
        .unwrap();
    let asked = google.asked();
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert!(asked
        .iter()
        .all(|one| one.starts_with("PATCH /upload/files/")));
    assert_eq!(steps, [Step::Upload(Category::Bookmarks), Step::Finish]);
    assert_eq!(next.categories[&Category::Bookmarks].items, 2);
    assert_eq!(next.categories[&Category::Settings].items, 9);
    assert_eq!(layout.manifest(&google.http, "t").await.unwrap(), next);
}

#[tokio::test]
async fn every_version_is_listed_and_read_only_as_the_manifest_has_it() {
    let google = Google::start().await;
    for (version, saved_at) in [("1.0.7", 100), (VERSION, 500)] {
        let mut layout = Layout::ensure(&google.http, "t", version).await.unwrap();
        let target = Target {
            version,
            saved_at,
            ..target()
        };
        layout
            .push(
                &google.http,
                "t",
                &target,
                Manifest::default(),
                &[payload(Category::Bookmarks, version, 3)],
                |_| {},
            )
            .await
            .unwrap();
    }
    // One that was never finished is listed, with nothing to restore.
    Layout::ensure(&google.http, "t", "1.0.9").await.unwrap();
    let backups = Backup::list(&google.http, "t").await.unwrap();
    let versions: Vec<_> = backups.iter().map(|one| one.version.as_str()).collect();
    assert_eq!(versions, [VERSION, "1.0.7", "1.0.9"]);
    assert_eq!(backups[2].manifest, None);
    let read = backups[1]
        .read(&google.http, "t", Category::Bookmarks)
        .await
        .unwrap();
    assert_eq!(read.as_slice(), b"1.0.7");
    assert_eq!(
        backups[1]
            .read(&google.http, "t", Category::Spaces)
            .await
            .unwrap_err(),
        CloudError::Gone
    );
    // Changed by another hand, it is not what was backed up.
    for file in google.state.lock().unwrap().files.values_mut() {
        if file.name == "bookmarks.json" {
            file.content = b"tampered".to_vec();
        }
    }
    assert_eq!(
        backups[1]
            .read(&google.http, "t", Category::Bookmarks)
            .await
            .unwrap_err(),
        CloudError::Malformed
    );
}

#[tokio::test]
async fn a_large_category_goes_up_whole() {
    let google = Google::start().await;
    let mut layout = Layout::ensure(&google.http, "t", VERSION).await.unwrap();
    let text = "0123456789abcdef".repeat(400_000);
    for _ in 0..2 {
        layout
            .push(
                &google.http,
                "t",
                &target(),
                Manifest::default(),
                &[payload(Category::Bookmarks, &text, 1)],
                |_| {},
            )
            .await
            .unwrap();
    }
    let kept = google
        .at(&format!("{ROOT}/bookmarks/bookmarks.json"))
        .unwrap();
    assert_eq!(kept.len(), text.len());
    assert!(kept == text.as_bytes());
}

#[tokio::test]
async fn a_folder_that_was_deleted_and_a_full_drive_are_told_apart() {
    let google = Google::start().await;
    let mut layout = Layout::ensure(&google.http, "t", VERSION).await.unwrap();
    let one = [payload(Category::Bookmarks, "[]", 0)];
    layout
        .push(
            &google.http,
            "t",
            &target(),
            Manifest::default(),
            &one,
            |_| {},
        )
        .await
        .unwrap();
    for (status, reason, told) in [
        (401, "authError", CloudError::SignedOut),
        (403, "storageQuotaExceeded", CloudError::Full),
        (403, "userRateLimitExceeded", CloudError::Busy),
        (
            403,
            "insufficientPermissions",
            CloudError::MissingPermission,
        ),
        (500, "backendError", CloudError::Busy),
    ] {
        google.state.lock().unwrap().refuse.push((
            status,
            json!({ "error": { "errors": [{ "reason": reason }] } }),
        ));
        let error = layout
            .push(
                &google.http,
                "t",
                &target(),
                Manifest::default(),
                &one,
                |_| {},
            )
            .await
            .unwrap_err();
        assert_eq!(error, told, "{reason}");
    }
    google.state.lock().unwrap().files.clear();
    let error = layout
        .push(
            &google.http,
            "t",
            &target(),
            Manifest::default(),
            &one,
            |_| {},
        )
        .await
        .unwrap_err();
    assert_eq!(error, CloudError::Gone);
}
