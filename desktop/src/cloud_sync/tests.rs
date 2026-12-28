//! Backing up and restoring against a Google of our own, with the real store
//! and Windows' own sealing, in folders that are gone afterwards.

use std::sync::Mutex;
use std::time::Instant;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use zephium_cloud_sync::google::Google;
use zephium_cloud_sync::Outcome;
use zephium_core::blocker::{BlockerSite, SitePreferenceChange};
use zephium_core::bookmarks::{BookmarkReply, BookmarkRequest};
use zephium_core::cloud::CloudNode;
use zephium_core::ids::SpaceId;
use zephium_core::ports::store::Store as _;
use zephium_core::profiles::ProfileKind;
use zephium_core::session::{PersistedProfile, PersistedSpace, SessionState};

use super::keep::State;
use super::*;

const PHRASE: &str = "kuda baterai staples";
const ROOT: &str = "Backup Settingan Zephium Version (1.0.8)";

struct Desk {
    store: Arc<SqliteStore>,
    places: Mutex<Vec<CloudPlace>>,
    extensions: Mutex<Vec<ListedExtension>>,
    opened: Mutex<Vec<String>>,
    closed_ports: Mutex<Vec<u16>>,
    shown_settings: std::sync::atomic::AtomicUsize,
    seen: Mutex<Vec<(CloudPhase, bool, bool)>>,
    service: Mutex<Option<std::sync::Weak<Service>>>,
}

fn place(name: &str) -> CloudPlace {
    let storage = ProfileId::generate();
    CloudPlace {
        space: CloudSpace {
            profile: "Pribadi".into(),
            main: true,
            name: name.into(),
            look: Default::default(),
            essentials: Vec::new(),
            pinned: Vec::new(),
        },
        profile_id: storage,
        space_id: SpaceId::generate(),
        storage,
    }
}

/// Has the store know the Spaces, as the shell does.
fn known(store: &SqliteStore, places: &[CloudPlace]) {
    store.save_session(SessionState {
        profiles: places
            .iter()
            .enumerate()
            .map(|(at, place)| PersistedProfile {
                id: place.profile_id,
                name: place.space.name.clone(),
                kind: if at == 0 {
                    ProfileKind::Default
                } else {
                    ProfileKind::Named
                },
            })
            .collect(),
        spaces: places
            .iter()
            .map(|place| PersistedSpace {
                id: place.space_id,
                profile: place.profile_id,
                storage_profile: Some(place.storage),
                name: place.space.name.clone(),
                look: Default::default(),
            })
            .collect(),
        items: Vec::new(),
        active_item: None,
        active_space: places.first().map(|place| place.space_id),
        splits: None,
        recently_closed: Vec::new(),
    });
    assert!(store.flush());
}

impl Host for Desk {
    fn places(&self) -> Option<Vec<CloudPlace>> {
        Some(self.places.lock().unwrap().clone())
    }
    fn extensions(&self, _: ProfileId) -> Vec<ListedExtension> {
        self.extensions.lock().unwrap().clone()
    }
    /// By profile and name, as the shell does.
    fn restore_spaces(&self, spaces: Vec<CloudSpace>, _: bool) -> Option<CloudRestored> {
        let mut places = self.places.lock().unwrap();
        let mut done = CloudRestored::default();
        for space in spaces {
            let here = places.iter_mut().find(|here| {
                (&here.space.profile, &here.space.name) == (&space.profile, &space.name)
            });
            done.storages.push(Some(match here {
                Some(here) => {
                    if here.space.pinned.is_empty() {
                        done.added += space.pinned.len() as u32;
                        here.space.pinned = space.pinned;
                    }
                    here.storage
                }
                None => {
                    done.added += 1;
                    let made = CloudPlace {
                        space: space.clone(),
                        ..place(&space.name)
                    };
                    places.push(made.clone());
                    made.storage
                }
            }));
        }
        known(&self.store, &places);
        Some(done)
    }
    fn set_setting(&self, key: &str, value: &str) {
        self.store.set_app_setting(key.into(), value.into());
    }
    fn reload_blocker_sites(&self, _: ProfileId) {}
    fn bookmarks_changed(&self) {}
    fn route(&self) -> Result<Route, CloudError> {
        Ok(Route::Direct)
    }
    /// The person, who agrees at once.
    fn open_page(&self, address: &str) -> bool {
        self.opened.lock().unwrap().push(address.to_owned());
        let page = url::Url::parse(address).unwrap();
        let asked = |name: &str| {
            page.query_pairs()
                .find(|(key, _)| key == name)
                .unwrap()
                .1
                .into_owned()
        };
        let back = url::Url::parse(&asked("redirect_uri")).unwrap();
        let state = asked("state");
        tokio::spawn(async move {
            let port = back.port().unwrap();
            let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .unwrap();
            let ask = format!(
                "GET {}?code=yes&state={state} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n",
                back.path()
            );
            stream.write_all(ask.as_bytes()).await.unwrap();
            let _ = stream.read_to_end(&mut Vec::new()).await;
        });
        true
    }
    fn close_sign_in(&self, port: u16) {
        self.closed_ports.lock().unwrap().push(port);
    }
    fn show_settings(&self) {
        self.shown_settings
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
    fn changed(&self) {
        let weak = self.service.lock().unwrap().clone();
        if let Some(service) = weak.and_then(|weak| weak.upgrade()) {
            let status = view(&service);
            self.seen
                .lock()
                .unwrap()
                .push((status.phase, status.connected, status.signing_in));
        }
    }
}

/// A computer with a Zephium of its own.
struct Computer {
    service: Arc<Service>,
    desk: Arc<Desk>,
    folder: tempfile::TempDir,
}

/// A store's first files take a while; many tests making theirs at once would
/// run into the time a request may take.
static MAKING: Mutex<()> = Mutex::new(());

impl Computer {
    fn new(google: &Google, name: &str) -> Self {
        let _alone = MAKING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let folder = tempfile::tempdir().unwrap();
        let desk = Arc::new(Desk {
            store: Arc::new(SqliteStore::open(folder.path()).unwrap()),
            places: Mutex::new(vec![place("Utama")]),
            extensions: Mutex::default(),
            opened: Mutex::default(),
            closed_ports: Mutex::default(),
            shown_settings: Default::default(),
            seen: Mutex::default(),
            service: Mutex::default(),
        });
        known(&desk.store, &desk.places.lock().unwrap());
        let storage = desk.places.lock().unwrap()[0].storage;
        let from = Instant::now();
        while !matches!(
            desk.store.bookmarks(storage, BookmarkRequest::All),
            BookmarkReply::Nodes(_)
        ) {
            assert!(from.elapsed() < Duration::from_secs(60), "no store");
        }
        let service = Self::service(google, &desk, folder.path(), name, "1.0.8");
        Self {
            service,
            desk,
            folder,
        }
    }

    fn service(
        google: &Google,
        desk: &Arc<Desk>,
        folder: &Path,
        name: &str,
        version: &str,
    ) -> Arc<Service> {
        let service = Arc::new(Service::new(Setup {
            store: desk.store.clone(),
            host: desk.clone(),
            folder: folder.to_owned(),
            version: version.into(),
            device: name.into(),
            credentials: Some(Credentials {
                id: "client".into(),
                secret: Zeroizing::new("quiet".into()),
            }),
            endpoints: google.endpoints.clone(),
        }));
        *desk.service.lock().unwrap() = Some(Arc::downgrade(&service));
        service
    }

    /// A page is opened, a minute after the last one.
    async fn browses(&self) {
        let pass = self.service.gate.asked().unwrap();
        self.service.clone().opened(pass).await;
    }

    fn storage(&self) -> ProfileId {
        self.desk.places.lock().unwrap()[0].storage
    }

    fn bookmark(&self, title: &str, url: &str) {
        let added = self.desk.store.bookmarks(
            self.storage(),
            BookmarkRequest::AddLink {
                parent: None,
                title: title.into(),
                url: url.into(),
                if_absent: false,
            },
        );
        assert!(matches!(added, BookmarkReply::Added(_)), "{added:?}");
    }

    fn bookmarks(&self) -> Vec<String> {
        let BookmarkReply::Nodes(nodes) = self
            .desk
            .store
            .bookmarks(self.storage(), BookmarkRequest::All)
        else {
            panic!("no bookmarks");
        };
        let mut titles: Vec<String> = nodes.into_iter().map(|node| node.title).collect();
        titles.sort();
        titles
    }

    fn login(&self, username: &str, password: &str) {
        crate::autofill::cloud::tests::login(
            &self.desk.store,
            self.storage(),
            "https://bank.example",
            username,
            password,
        );
    }

    fn logins(&self) -> Vec<(String, String)> {
        crate::autofill::cloud::tests::logins(&self.desk.store, self.storage())
    }

    fn pauses(&self, site: &str) {
        let now = content::site_rules(&self.desk.store, self.storage()).unwrap();
        let next = now
            .changed(SitePreferenceChange::Pause {
                site: BlockerSite::try_from(site.to_owned()).unwrap(),
                paused: true,
            })
            .unwrap();
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        assert!(self.desk.store.update_profile_blocker_sites(
            self.storage(),
            now.revision(),
            Arc::new(next),
            Box::new(move |_| send.send(()).unwrap()),
        ));
        receive.recv_timeout(STORE_ANSWERS_IN).unwrap();
    }

    fn phrase(&self) {
        self.service
            .set_phrase(Some(Zeroizing::new(PHRASE.into())), true)
            .unwrap();
    }

    /// Everything a backup can hold, each a little.
    fn fill(&self) {
        self.bookmark("Berita", "https://berita.example/");
        self.login("lily", "rahasia-sekali");
        self.pauses("toko.example");
        self.desk
            .store
            .set_app_setting("ui.density".into(), "compact".into());
        self.desk
            .store
            .set_app_setting("mcp.port".into(), "4242".into());
        self.desk.places.lock().unwrap()[0].space.pinned = vec![CloudNode::Tab {
            url: "https://surat.example/kotak".into(),
            title: "Surat (3)".into(),
        }];
        *self.desk.extensions.lock().unwrap() = vec![ListedExtension {
            id: "a".repeat(32),
            name: "Pembaca".into(),
            version: "1.0".into(),
            enabled: true,
        }];
    }
}

fn import(folder: String, categories: &[Category], replace: bool) -> Import {
    Import {
        folder,
        categories: categories.iter().copied().collect(),
        replace,
        passphrase: categories
            .contains(&Category::Passwords)
            .then(|| Zeroizing::new(PHRASE.into())),
        remember: true,
    }
}

fn writes(asked: &[String]) -> usize {
    asked.iter().filter(|line| !line.starts_with("GET")).count()
}

#[tokio::test]
async fn nothing_new_asks_nothing_of_google_and_one_change_uploads_one_category() {
    let google = Google::start().await;
    let here = Computer::new(&google, "MEJA");
    here.fill();
    here.phrase();
    here.service.clone().sign_in().await.unwrap();
    // The folder and its six are there from the start.
    for category in Category::ALL {
        assert!(google
            .at(&format!("{ROOT}/{}", category.folder()))
            .is_some());
    }
    here.browses().await;
    for category in Category::ALL {
        let path = format!("{ROOT}/{}/{}", category.folder(), category.file());
        assert!(google.at(&path).is_some(), "{path}");
    }
    assert!(!view(&here.service).changes);

    google.asked();
    for _ in 0..25 {
        here.browses().await;
    }
    assert_eq!(google.asked(), Vec::<String>::new());

    // A pinned page that moved on is no change, and neither is a login that
    // was sealed anew with the same in it.
    here.desk.places.lock().unwrap()[0].space.pinned = vec![CloudNode::Tab {
        url: "https://surat.example/kotak/9".into(),
        title: "Surat (4)".into(),
    }];
    here.login("lily", "rahasia-sekali");
    here.browses().await;
    assert_eq!(google.asked(), Vec::<String>::new());

    here.bookmark("Resep", "https://resep.example/");
    here.service.look_again().await;
    let status = view(&here.service);
    let changed: Vec<_> = status.categories.iter().filter(|one| one.changed).collect();
    assert!(status.changes && changed.len() == 1);
    assert_eq!(changed[0].category, CloudCategory::Bookmarks);
    here.browses().await;
    // The bookmarks and the manifest, and no other file.
    assert_eq!(writes(&google.asked()), 2);
    let kept = google.at(&format!("{ROOT}/bookmarks/bookmarks.json"));
    assert!(String::from_utf8(kept.unwrap()).unwrap().contains("Resep"));

    here.login("lily", "yang-baru-lagi");
    here.browses().await;
    assert_eq!(writes(&google.asked()), 2);
}

#[tokio::test]
async fn many_pages_at_once_start_one_backup_and_a_minute_has_to_pass() {
    let google = Google::start().await;
    let here = Computer::new(&google, "MEJA");
    // Not connected, nothing is ever started.
    assert!(here.service.knock().is_none());
    here.service.clone().sign_in().await.unwrap();

    let mut passes: Vec<_> = (0..100).filter_map(|_| here.service.knock()).collect();
    assert_eq!(passes.len(), 1);
    // A backup by hand waits for it as well.
    let asked = Asked {
        categories: [Category::Bookmarks].into(),
        overwrite: false,
    };
    assert_eq!(here.service.clone().ask(asked).await, Err(Stop::Busy));
    here.service.clone().opened(passes.remove(0)).await;
    assert!(here.service.knock().is_none());

    let mut choices = here.service.live().choices.clone();
    choices.auto = false;
    here.service.choose(choices).unwrap();
    assert!(here.service.knock().is_none());
}

#[tokio::test]
async fn a_new_computer_never_writes_over_a_backup_by_itself() {
    let google = Google::start().await;
    let old = Computer::new(&google, "LAMA");
    old.fill();
    old.phrase();
    old.service.clone().sign_in().await.unwrap();
    old.browses().await;
    let kept = google.state.lock().unwrap().files.len();

    let new = Computer::new(&google, "BARU");
    new.bookmark("Baru", "https://baru.example/");
    new.service.clone().sign_in().await.unwrap();
    google.asked();
    let status = view(&new.service);
    assert!(
        matches!(&status.hold, Some(CloudHold::Found { device, version, .. })
            if device == "LAMA" && version == "1.0.8"),
        "{:?}",
        status.hold
    );
    assert!(new.service.knock().is_none());
    new.browses().await;
    let all = Asked {
        categories: [Category::Bookmarks].into(),
        overwrite: false,
    };
    assert_eq!(new.service.clone().ask(all).await, Err(Stop::Held));
    assert_eq!(google.asked(), Vec::<String>::new());

    // It is still so after a restart.
    let again = Computer::service(&google, &new.desk, new.folder.path(), "BARU", "1.0.8");
    assert!(view(&again).hold.is_some() && again.knock().is_none());

    // The wrong passphrase changes nothing.
    let folder = new.service.backups().await.unwrap()[0].folder.clone();
    let mut wrong = import(folder.clone(), &Category::ALL, false);
    wrong.passphrase = Some(Zeroizing::new("bukan yang itu".into()));
    let refused = new.service.clone().restore(wrong).await.err();
    assert_eq!(refused, Some(Stop::Failed(CloudError::WrongPassphrase)));
    assert_eq!(new.bookmarks(), ["Baru"]);

    let restored = new
        .service
        .clone()
        .restore(import(folder, &Category::ALL, false))
        .await
        .unwrap();
    assert_eq!(restored.extensions.len(), 1);
    assert_eq!(new.bookmarks(), ["Baru", "Berita"]);
    assert_eq!(new.logins(), [("lily".into(), "rahasia-sekali".into())]);
    assert_eq!(
        new.desk.store.app_setting("ui.density").as_deref(),
        Some("compact")
    );
    // What outside agents may reach is never taken from a file.
    assert_eq!(new.desk.store.app_setting("mcp.port"), None);
    let rules = content::site_rules(&new.desk.store, new.storage()).unwrap();
    assert_eq!(rules.paused_sites().count(), 1);
    assert_eq!(new.desk.places.lock().unwrap()[0].space.pinned.len(), 1);
    assert!(view(&new.service).hold.is_none());

    // What both have together goes to Drive once, in the same files.
    new.browses().await;
    let text = google.at(&format!("{ROOT}/bookmarks/bookmarks.json"));
    let text = String::from_utf8(text.unwrap()).unwrap();
    assert!(text.contains("Baru") && text.contains("Berita"));
    assert_eq!(google.state.lock().unwrap().files.len(), kept);
}

#[tokio::test]
async fn replacing_leaves_what_the_backup_holds_and_keeps_a_copy_of_before() {
    let google = Google::start().await;
    let old = Computer::new(&google, "LAMA");
    old.fill();
    old.phrase();
    old.service.clone().sign_in().await.unwrap();
    old.browses().await;

    let new = Computer::new(&google, "BARU");
    new.bookmark("Baru", "https://baru.example/");
    new.login("lily", "lain-sendiri");
    new.login("tamu", "akan-hilang");
    new.pauses("lain.example");
    new.service.clone().sign_in().await.unwrap();
    let folder = new.service.backups().await.unwrap()[0].folder.clone();
    let three = [Category::Bookmarks, Category::Passwords, Category::Adblock];
    new.service
        .clone()
        .restore(import(folder, &three, true))
        .await
        .unwrap();
    assert_eq!(new.bookmarks(), ["Berita"]);
    assert_eq!(new.logins(), [("lily".into(), "rahasia-sekali".into())]);
    let rules = content::site_rules(&new.desk.store, new.storage()).unwrap();
    let paused: Vec<&str> = rules.paused_sites().map(|site| site.as_str()).collect();
    assert_eq!(paused, ["toko.example"]);

    // What was left out of the restore is not written over in Drive.
    let off = new.service.live().choices.off.clone();
    assert!(off.contains(&Category::Settings) && !off.contains(&Category::Bookmarks));

    let mut before = Vec::new();
    for entry in walk(&new.folder.path().join("backups")) {
        before.extend(std::fs::read(entry).unwrap());
    }
    let before = String::from_utf8_lossy(&before);
    assert!(before.contains("https://baru.example/") && before.contains("tamu"));
    assert!(!before.contains("lain-sendiri") && !before.contains("akan-hilang"));
}

#[tokio::test]
async fn an_emptied_category_is_not_backed_up_until_the_person_says_so() {
    let google = Google::start().await;
    let here = Computer::new(&google, "MEJA");
    here.fill();
    here.service.clone().sign_in().await.unwrap();
    here.browses().await;
    let path = format!("{ROOT}/bookmarks/bookmarks.json");
    let kept = google.at(&path).unwrap();

    let BookmarkReply::Nodes(nodes) = here
        .desk
        .store
        .bookmarks(here.storage(), BookmarkRequest::All)
    else {
        panic!("no bookmarks");
    };
    for node in nodes {
        here.desk
            .store
            .bookmarks(here.storage(), BookmarkRequest::Remove { id: node.id });
    }
    here.browses().await;
    assert_eq!(google.at(&path).unwrap(), kept);
    assert_eq!(
        view(&here.service).hold,
        Some(CloudHold::Emptied {
            categories: vec![CloudCategory::Bookmarks]
        })
    );
    assert!(here.service.knock().is_none());

    let sure = Asked {
        categories: [Category::Bookmarks].into(),
        overwrite: true,
    };
    here.service.clone().ask(sure).await.unwrap();
    assert_ne!(google.at(&path).unwrap(), kept);
    assert!(view(&here.service).hold.is_none());
}

#[tokio::test]
async fn logins_wait_for_a_passphrase_and_never_leave_in_the_clear() {
    let google = Google::start().await;
    let here = Computer::new(&google, "MEJA");
    here.fill();
    here.service.clone().sign_in().await.unwrap();
    here.browses().await;
    let vault = format!("{ROOT}/passwords/vault.zenc");
    assert!(google.at(&vault).is_none());
    // They are not what makes the next pages look again and again.
    google.asked();
    here.browses().await;
    assert_eq!(google.asked(), Vec::<String>::new());
    let status = view(&here.service);
    assert!(!status.changes && !status.has_passphrase);
    let all = Asked {
        categories: Category::ALL.into(),
        overwrite: false,
    };
    let done = here.service.clone().ask(all).await;
    assert_eq!(done, Err(Stop::NeedsPassphrase));

    let short = Some(Zeroizing::new("pendek".to_owned()));
    assert_eq!(
        here.service.set_phrase(short, true),
        Err(CloudError::WeakPassphrase)
    );
    here.phrase();
    here.browses().await;
    let sealed = google.at(&vault).unwrap();
    let opened = zephium_cloud_sync::open(PHRASE, &sealed).unwrap();
    assert!(String::from_utf8_lossy(&opened).contains("rahasia-sekali"));

    // Neither Drive nor this computer's own files show any of it.
    let mut everything: Vec<u8> = Vec::new();
    for file in google.state.lock().unwrap().files.values() {
        everything.extend(&file.content);
    }
    for file in walk(&here.folder.path().join("cloud-sync")) {
        everything.extend(std::fs::read(file).unwrap());
    }
    let everything = String::from_utf8_lossy(&everything);
    for secret in [
        "rahasia-sekali",
        PHRASE,
        "refresh",
        "lily@example.com",
        "4242",
    ] {
        assert!(!everything.contains(secret), "{secret}");
    }
}

#[tokio::test]
async fn a_folder_deleted_in_drive_and_a_new_version_get_everything_again() {
    let google = Google::start().await;
    let here = Computer::new(&google, "MEJA");
    here.fill();
    here.service.clone().sign_in().await.unwrap();
    here.browses().await;
    google.state.lock().unwrap().files.clear();
    here.bookmark("Resep", "https://resep.example/");
    here.browses().await;
    assert!(google
        .at(&format!("{ROOT}/settings/settings.json"))
        .is_some());

    let newer = Computer::service(&google, &here.desk, here.folder.path(), "MEJA", "1.0.9");
    // Nothing changed: the new version alone makes no folder.
    google.asked();
    newer.clone().opened(newer.gate.asked().unwrap()).await;
    assert_eq!(google.asked(), Vec::<String>::new());
    here.bookmark("Musik", "https://musik.example/");
    newer.clone().opened(newer.gate.asked().unwrap()).await;
    let next = "Backup Settingan Zephium Version (1.0.9)";
    assert!(google.at(&format!("{next}/spaces/spaces.json")).is_some());
    assert!(google.at(&format!("{ROOT}/spaces/spaces.json")).is_some());
}

#[tokio::test]
async fn signing_out_leaves_nothing_of_the_account_here() {
    let google = Google::start().await;
    let here = Computer::new(&google, "MEJA");
    here.phrase();
    here.service.clone().sign_in().await.unwrap();
    here.browses().await;
    here.service.sign_out().await;
    let status = view(&here.service);
    assert!(!status.connected && status.email.is_empty() && !status.remembers_passphrase);
    let left: Vec<_> = walk(&here.folder.path().join("cloud-sync"))
        .into_iter()
        .filter(|file| !file.ends_with("choices.json"))
        .collect();
    assert_eq!(left, Vec::<std::path::PathBuf>::new());
    // The backup itself is the person's, and stays.
    assert!(google.at(&format!("{ROOT}/manifest.json")).is_some());
}

#[tokio::test]
async fn what_ends_after_signing_out_writes_nothing_down() {
    let google = Google::start().await;
    let here = Computer::new(&google, "MEJA");
    here.fill();
    here.service.clone().sign_in().await.unwrap();
    let kept = |name: &str| here.folder.path().join("cloud-sync").join(name).exists();
    let signed_out = Err(Stop::Failed(CloudError::SignedOut));

    // New keys come in while the person signs out.
    let session = here.service.session().unwrap();
    here.service.live().signed.as_mut().unwrap().tokens.until = 0;
    let token = here.service.token(&google.http, session);
    let (token, ()) = tokio::join!(token, here.service.sign_out());
    assert_eq!(token.err(), Some(CloudError::SignedOut));
    assert!(!kept("keys.bin") && here.service.live().signed.is_none());

    // And so does a backup, also when somebody signed in again since.
    here.service.clone().sign_in().await.unwrap();
    let asked = || Asked {
        categories: [Category::Bookmarks].into(),
        overwrite: true,
    };
    let (backup, ()) = tokio::join!(here.service.clone().ask(asked()), here.service.sign_out());
    assert_eq!(backup, signed_out);
    assert!(!kept("state.bin") && !kept("keys.bin"));

    here.service.clone().sign_in().await.unwrap();
    let before = here.service.session().unwrap();
    here.service.sign_out().await;
    here.service.clone().sign_in().await.unwrap();
    let late = State {
        settled: true,
        vault_look: "of the last account".into(),
        ..State::default()
    };
    assert_eq!(
        here.service.keep_state(before, late),
        Err(CloudError::SignedOut)
    );
    assert_eq!(here.service.live().state.vault_look, "");
}

#[tokio::test]
async fn logins_of_two_profiles_stay_apart_where_their_spaces_have_one_name() {
    let google = Google::start().await;
    let old = Computer::new(&google, "LAMA");
    let mut job = place("Utama");
    job.space.profile = "Kantor".into();
    job.space.main = false;
    old.desk.places.lock().unwrap().push(job.clone());
    known(&old.desk.store, &old.desk.places.lock().unwrap());
    old.login("lily", "milik-pribadi");
    let at_work = |storage, password| {
        crate::autofill::cloud::tests::login(
            &old.desk.store,
            storage,
            "https://bank.example",
            "lily",
            password,
        );
    };
    at_work(job.storage, "milik-kantor");
    old.phrase();
    old.service.clone().sign_in().await.unwrap();
    old.browses().await;

    // The new computer has no such profile yet.
    let new = Computer::new(&google, "BARU");
    new.service.clone().sign_in().await.unwrap();
    let folder = new.service.backups().await.unwrap()[0].folder.clone();
    for replace in [false, true] {
        let wanted = import(folder.clone(), &[Category::Passwords], replace);
        new.service.clone().restore(wanted).await.unwrap();
        let places = new.desk.places.lock().unwrap().clone();
        assert_eq!(places.len(), 2);
        assert_eq!(places[1].space.profile, "Kantor");
        let of = |place: &CloudPlace| {
            crate::autofill::cloud::tests::logins(&new.desk.store, place.storage)
        };
        assert_eq!(of(&places[0]), [("lily".into(), "milik-pribadi".into())]);
        assert_eq!(of(&places[1]), [("lily".into(), "milik-kantor".into())]);
    }
}

/// How long opening a page waits, and how long looking takes on its thread.
/// `cargo test -p zephium-desktop -- --ignored --nocapture cloud_sync::tests::measured`
#[tokio::test]
#[ignore = "a measurement, not a check"]
async fn measured() {
    let google = Google::start().await;
    let here = Computer::new(&google, "MEJA");
    here.fill();
    here.phrase();
    for n in 0..2000 {
        here.bookmark(&format!("Halaman {n}"), &format!("https://b{n}.example/"));
    }
    for n in 0..300 {
        here.login(&format!("orang{n}"), "rahasia-sekali");
    }
    here.service.clone().sign_in().await.unwrap();
    here.browses().await;
    google.asked();

    let median = |mut times: Vec<std::time::Duration>| {
        times.sort_unstable();
        (times[times.len() / 2], times[times.len() * 99 / 100])
    };
    let timed = |work: &dyn Fn()| {
        median(
            (0..200)
                .map(|_| {
                    let from = Instant::now();
                    work();
                    from.elapsed()
                })
                .collect(),
        )
    };
    let looked = timed(&|| {
        assert!(!here
            .service
            .look(&Category::ALL.into())
            .unwrap()
            .diff
            .has_changes());
    });
    here.service
        .gate
        .asked()
        .unwrap()
        .finish(Outcome::Settled, Instant::now());
    let rounds = 1_000_000u32;
    let from = Instant::now();
    for _ in 0..rounds {
        assert!(std::hint::black_box(here.service.knock()).is_none());
    }
    let resting = from.elapsed() / rounds;
    println!("within the minute: {resting:?} per page opened");
    println!(
        "looked, 2001 bookmarks and 301 logins: median {:?}, p99 {:?}",
        looked.0, looked.1
    );
    assert_eq!(google.asked(), Vec::<String>::new());
}

#[tokio::test]
async fn sign_in_closes_callback_returns_to_settings_and_rolls_back_on_missing_drive_permission() {
    let google = Google::start().await;
    let here = Computer::new(&google, "MEJA");

    // 1. Missing Drive permission (403 insufficientPermissions) during post-profile
    //    Drive folder check must roll back early-saved credentials & DPAPI files,
    //    close the callback tab, return to Settings, and surface MissingPermission.
    google.state.lock().unwrap().refuse = vec![
        // /token succeeds with drive.file in scope:
        (
            200,
            serde_json::json!({
                "access_token": "access",
                "refresh_token": "refresh",
                "expires_in": 3600,
                "scope": zephium_cloud_sync::SCOPES,
            }),
        ),
        // /userinfo succeeds:
        (
            200,
            serde_json::json!({
                "sub": "7",
                "name": "Lily",
                "email": "lily@example.com",
            }),
        ),
        // First Drive API call returns 403 insufficientPermissions:
        (
            403,
            serde_json::json!({
                "error": { "errors": [{ "reason": "insufficientPermissions" }] }
            }),
        ),
    ];

    let err = here.service.clone().sign_in().await.unwrap_err();
    assert_eq!(err, Stop::Failed(CloudError::MissingPermission));
    let after_fail = view(&here.service);
    assert!(!after_fail.connected && !after_fail.signing_in);
    assert_eq!(after_fail.phase, CloudPhase::Idle);
    assert_eq!(after_fail.problem, Some(CloudProblem::MissingPermission));
    assert!(!here.folder.path().join("cloud-sync/keys.bin").exists());
    assert!(!here.folder.path().join("cloud-sync/state.bin").exists());
    assert_eq!(here.desk.closed_ports.lock().unwrap().len(), 1);
    assert!(
        here.desk
            .shown_settings
            .load(std::sync::atomic::Ordering::SeqCst)
            >= 1
    );

    // 2. Full successful sign-in emits SigningIn -> Connecting -> Looking (with
    //    account already visible & cancellable) -> Idle (Connected).
    here.desk.seen.lock().unwrap().clear();
    here.desk.closed_ports.lock().unwrap().clear();
    here.service.clone().sign_in().await.unwrap();

    let seen = here.desk.seen.lock().unwrap().clone();
    assert_eq!(
        seen,
        vec![
            (CloudPhase::SigningIn, false, true),
            (CloudPhase::Connecting, false, true),
            (CloudPhase::Looking, true, true),
            (CloudPhase::Idle, true, false),
        ]
    );
    assert_eq!(here.desk.closed_ports.lock().unwrap().len(), 1);
    let final_status = view(&here.service);
    assert!(final_status.connected && !final_status.signing_in && final_status.has_folder);
    assert_eq!(final_status.problem, None);
}

#[test]
fn legacy_work_keys_in_cloud_backup_are_silently_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(SqliteStore::open(dir.path()).unwrap());
    let desk = Desk {
        store: store.clone(),
        places: Mutex::new(Vec::new()),
        extensions: Mutex::new(Vec::new()),
        opened: Mutex::new(Vec::new()),
        closed_ports: Mutex::new(Vec::new()),
        shown_settings: std::sync::atomic::AtomicUsize::new(0),
        seen: Mutex::new(Vec::new()),
        service: Mutex::new(None),
    };
    let legacy_json = br#"{
        "schema": 1,
        "values": {
            "mode": "work",
            "work.enabled": "true",
            "work.screenshots": "true",
            "work.favourite-models": "anthropic/claude-opus-4",
            "ai.enabled": "true",
            "ui.density": "compact"
        }
    }"#;
    let mut plan = restore::Plan::default();
    plan.take(Category::Settings, legacy_json)
        .expect("legacy Work keys must deserialize cleanly");
    let restored = restore::write(&store, &desk, plan, true)
        .expect("legacy Work keys must be silently skipped during restore");
    assert_eq!(restored.changed.get(&Category::Settings), Some(&1));
    assert_eq!(store.app_setting("ui.density").as_deref(), Some("compact"));
    assert_eq!(store.app_setting("work.enabled"), None);
    assert_eq!(store.app_setting("mode"), None);
}

fn walk(folder: &Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(walk(&path));
        } else {
            found.push(path);
        }
    }
    found
}
