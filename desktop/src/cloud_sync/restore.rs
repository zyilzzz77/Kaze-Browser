//! Writing a backup back. Everything is read, checked and opened before the
//! first change is made; what it holds is treated as anything from outside is.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Deserialize;
use zephium_cloud_sync::{Category, CloudError};
use zephium_core::blocker::{BlockerSite, PersonalHide, SitePreferenceChange};
use zephium_core::bookmarks::{BookmarkReply, BookmarkRequest, ImportNode};
use zephium_core::cloud::CloudSpace;
use zephium_core::ids::ProfileId;
use zephium_core::ports::store::{BlockerSiteUpdateOutcome, Store as _};
use zephium_store::SqliteStore;

use super::content::{portable, site_rules, ListedExtension};
use super::Host;
use crate::autofill::cloud as vault;

#[derive(Deserialize)]
struct Document<T> {
    schema: u32,
    spaces: Vec<Named<T>>,
}

#[derive(Deserialize)]
struct Named<T> {
    profile: String,
    #[serde(default)]
    main: bool,
    name: String,
    #[serde(flatten)]
    holds: T,
}

#[derive(Deserialize)]
struct Links {
    nodes: Vec<Link>,
}

#[derive(Deserialize)]
struct Link {
    title: String,
    url: Option<String>,
    #[serde(default)]
    children: Vec<Link>,
}

#[derive(Deserialize)]
struct Rules {
    exceptions: Vec<String>,
    hidden: Vec<Hidden>,
}

#[derive(Deserialize)]
struct Hidden {
    site: String,
    selector: String,
    label: String,
    enabled: bool,
}

#[derive(Deserialize)]
struct Extensions {
    extensions: Vec<ListedExtension>,
}

#[derive(Deserialize)]
struct Settings {
    schema: u32,
    values: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Spaces {
    schema: u32,
    spaces: Vec<CloudSpace>,
}

/// A backup's content, understood but not yet written.
#[derive(Default)]
pub(super) struct Plan {
    bookmarks: Option<Vec<Named<Links>>>,
    vault: Option<vault::VaultDocument>,
    settings: Option<BTreeMap<String, String>>,
    spaces: Option<Vec<CloudSpace>>,
    rules: Option<Vec<Named<Rules>>>,
    extensions: Vec<ListedExtension>,
}

fn document<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<Vec<Named<T>>, CloudError> {
    serde_json::from_slice::<Document<T>>(bytes)
        .ok()
        .filter(|document| document.schema == 1)
        .map(|document| document.spaces)
        .ok_or(CloudError::Malformed)
}

impl Plan {
    /// Takes one category in. A vault comes opened.
    pub fn take(&mut self, category: Category, bytes: &[u8]) -> Result<(), CloudError> {
        match category {
            Category::Bookmarks => self.bookmarks = Some(document(bytes)?),
            Category::Passwords => {
                self.vault = Some(vault::read_document(bytes).ok_or(CloudError::Malformed)?);
            }
            Category::Settings => {
                let settings: Settings =
                    serde_json::from_slice(bytes).map_err(|_| CloudError::Malformed)?;
                if settings.schema != 1 {
                    return Err(CloudError::Malformed);
                }
                self.settings = Some(settings.values);
            }
            Category::Spaces => {
                let spaces: Spaces =
                    serde_json::from_slice(bytes).map_err(|_| CloudError::Malformed)?;
                if spaces.schema != 1 {
                    return Err(CloudError::Malformed);
                }
                self.spaces = Some(spaces.spaces);
            }
            Category::Adblock => self.rules = Some(document(bytes)?),
            Category::Extensions => {
                let mut seen = HashSet::new();
                self.extensions = document::<Extensions>(bytes)?
                    .into_iter()
                    .flat_map(|space| space.holds.extensions)
                    .filter(|one| seen.insert(one.id.clone()))
                    .take(200)
                    .collect();
            }
        }
        Ok(())
    }

    /// Every Space the content belongs to, once each. Several may have one
    /// name; every category lists them in the same order.
    fn spaces_of_content(&self) -> Vec<CloudSpace> {
        let bare = |profile: &str, main: bool, name: &str| CloudSpace {
            profile: profile.to_owned(),
            main,
            name: name.to_owned(),
            look: Default::default(),
            essentials: Vec::new(),
            pinned: Vec::new(),
        };
        let lists: [Vec<CloudSpace>; 3] = [
            self.bookmarks
                .iter()
                .flatten()
                .map(|space| bare(&space.profile, space.main, &space.name))
                .collect(),
            self.vault
                .iter()
                .flat_map(|vault| &vault.spaces)
                .map(|space| bare(&space.profile, space.main, &space.name))
                .collect(),
            self.rules
                .iter()
                .flatten()
                .map(|space| bare(&space.profile, space.main, &space.name))
                .collect(),
        ];
        let mut seen = HashSet::new();
        let mut spaces = Vec::new();
        for list in lists {
            let mut nth = Nth::default();
            for space in list {
                if seen.insert(nth.key(&space.profile, &space.name)) {
                    spaces.push(space);
                }
            }
        }
        spaces
    }
}

/// Tells Spaces of the same names apart by their order.
type Key = (String, String, usize);

#[derive(Default)]
struct Nth(HashMap<(String, String), usize>);

impl Nth {
    fn key(&mut self, profile: &str, name: &str) -> Key {
        let names = (profile.to_owned(), name.to_owned());
        let count = self.0.entry(names.clone()).or_default();
        *count += 1;
        (names.0, names.1, *count)
    }
}

#[derive(Default)]
pub(super) struct Restored {
    pub changed: BTreeMap<Category, u32>,
    /// Extensions of the backup that are not installed here.
    pub extensions: Vec<ListedExtension>,
}

pub(super) fn write(
    store: &SqliteStore,
    host: &dyn Host,
    plan: Plan,
    replace: bool,
) -> Result<Restored, CloudError> {
    let mut restored = Restored::default();
    if let Some(values) = &plan.settings {
        let mut count = 0;
        for (key, value) in values {
            if !portable(key) || !zephium_core::preferences::value_allowed(key, value) {
                continue;
            }
            let here = store.app_setting(key);
            // Merged, what the person chose here stays.
            if here.as_ref() == Some(value) || (here.is_some() && !replace) {
                continue;
            }
            host.set_setting(key, value);
            count += 1;
        }
        restored.changed.insert(Category::Settings, count);
    }
    if let Some(spaces) = &plan.spaces {
        let done = host
            .restore_spaces(spaces.clone(), replace)
            .ok_or(CloudError::Local)?;
        restored.changed.insert(Category::Spaces, done.added);
    }
    // What belongs to a Space that is not here yet needs it first. Those are
    // made empty, and the shell says where each keeps its data: a Space of
    // the same name in another profile is another Space.
    let spaces = plan.spaces_of_content();
    let mut homes: HashMap<Key, ProfileId> = HashMap::new();
    if !spaces.is_empty() {
        let done = host
            .restore_spaces(spaces.clone(), false)
            .filter(|done| done.storages.len() == spaces.len())
            .ok_or(CloudError::Local)?;
        let mut nth = Nth::default();
        for (space, storage) in spaces.iter().zip(done.storages) {
            let key = nth.key(&space.profile, &space.name);
            homes.insert(key, storage.ok_or(CloudError::Local)?);
        }
    }

    if let Some(spaces) = plan.bookmarks {
        let mut count = 0;
        let mut nth = Nth::default();
        for space in spaces {
            let Some(storage) = homes.get(&nth.key(&space.profile, &space.name)).copied() else {
                continue;
            };
            count += bookmarks(store, storage, space.holds.nodes, replace)?;
        }
        host.bookmarks_changed();
        restored.changed.insert(Category::Bookmarks, count);
    }
    if let Some(document) = &plan.vault {
        let mut count = 0;
        let mut nth = Nth::default();
        for space in &document.spaces {
            let Some(storage) = homes.get(&nth.key(&space.profile, &space.name)).copied() else {
                continue;
            };
            count +=
                vault::restore_space(store, storage, space, replace).ok_or(CloudError::Local)?;
        }
        restored.changed.insert(Category::Passwords, count);
    }
    if let Some(spaces) = plan.rules {
        let mut count = 0;
        let mut nth = Nth::default();
        for space in spaces {
            let Some(storage) = homes.get(&nth.key(&space.profile, &space.name)).copied() else {
                continue;
            };
            count += rules(store, storage, &space.holds, replace)?;
            host.reload_blocker_sites(storage);
        }
        restored.changed.insert(Category::Adblock, count);
    }
    if !plan.extensions.is_empty() {
        let here: HashSet<String> = host
            .places()
            .ok_or(CloudError::Local)?
            .iter()
            .flat_map(|place| host.extensions(place.storage))
            .map(|one| one.id)
            .collect();
        restored.extensions = plan
            .extensions
            .into_iter()
            .filter(|one| !here.contains(&one.id))
            .collect();
    }
    Ok(restored)
}

fn import_node(link: Link, depth: usize) -> Option<ImportNode> {
    if depth > 32 {
        return None;
    }
    Some(match link.url {
        Some(url) => ImportNode::Link {
            title: link.title,
            url,
        },
        None => ImportNode::Folder {
            title: link.title,
            children: link
                .children
                .into_iter()
                .filter_map(|child| import_node(child, depth + 1))
                .collect(),
        },
    })
}

fn bookmarks(
    store: &SqliteStore,
    storage: ProfileId,
    links: Vec<Link>,
    replace: bool,
) -> Result<u32, CloudError> {
    let failed = CloudError::Local;
    if replace {
        let BookmarkReply::Nodes(top) =
            store.bookmarks(storage, BookmarkRequest::Children { parent: None })
        else {
            return Err(failed);
        };
        for node in top {
            store.bookmarks(storage, BookmarkRequest::Remove { id: node.id });
        }
    }
    let mut count = 0;
    for link in links {
        // The store merges into a folder of the same title, and skips an
        // address that folder has already.
        let reply = match (link.url, link.children) {
            (Some(url), _) => {
                let there = store.bookmarks(
                    storage,
                    BookmarkRequest::Find {
                        query: None,
                        url: Some(url.clone()),
                        title: None,
                    },
                );
                if matches!(&there, BookmarkReply::Entries(found) if !found.is_empty()) {
                    continue;
                }
                store.bookmarks(
                    storage,
                    BookmarkRequest::AddLink {
                        parent: None,
                        title: link.title,
                        url,
                        if_absent: true,
                    },
                )
            }
            (None, children) => store.bookmarks(
                storage,
                BookmarkRequest::Import {
                    folder: link.title,
                    nodes: children
                        .into_iter()
                        .filter_map(|child| import_node(child, 0))
                        .collect(),
                },
            ),
        };
        match reply {
            BookmarkReply::Added(_) => count += 1,
            BookmarkReply::Imported { added, .. } => count += added,
            // One address no bookmark may have does not undo the rest.
            BookmarkReply::Failed(zephium_core::bookmarks::BookmarkFailure::Unavailable) => {
                return Err(failed);
            }
            _ => {}
        }
    }
    Ok(count)
}

fn rules(
    store: &SqliteStore,
    storage: ProfileId,
    rules: &Rules,
    replace: bool,
) -> Result<u32, CloudError> {
    let mut now = site_rules(store, storage).ok_or(CloudError::Local)?;
    let site = |text: &str| BlockerSite::try_from(text.to_owned()).ok();
    let mut changes = Vec::new();
    if replace {
        for kept in now.paused_sites() {
            if !rules
                .exceptions
                .iter()
                .any(|wanted| wanted == kept.as_str())
            {
                changes.push(SitePreferenceChange::Pause {
                    site: kept.clone(),
                    paused: false,
                });
            }
        }
        for hide in now.hides() {
            if !rules
                .hidden
                .iter()
                .any(|wanted| wanted.site == hide.site.as_str() && wanted.selector == hide.selector)
            {
                changes.push(SitePreferenceChange::RemoveHide { id: hide.id });
            }
        }
    }
    for wanted in rules.exceptions.iter().filter_map(|text| site(text)) {
        if !now.paused(&wanted) {
            changes.push(SitePreferenceChange::Pause {
                site: wanted,
                paused: true,
            });
        }
    }
    for wanted in &rules.hidden {
        let there = now
            .hides()
            .iter()
            .any(|hide| hide.site.as_str() == wanted.site && hide.selector == wanted.selector);
        // A selector may hide things and do nothing else; the blocker's own
        // grammar says which those are.
        let (false, Some(site), Some(selector)) = (
            there,
            site(&wanted.site),
            zephium_blocker::validate_personal_selector(&wanted.selector),
        ) else {
            continue;
        };
        changes.push(SitePreferenceChange::AddHide(PersonalHide {
            // The store gives it one of its own.
            id: 1,
            site,
            selector,
            label: wanted
                .label
                .chars()
                .filter(|c| !c.is_control())
                .take(120)
                .collect(),
            enabled: wanted.enabled,
        }));
    }
    let mut count = 0;
    for change in changes {
        // One that does not fit, or is refused, leaves the others.
        let Ok(changed) = now.changed(change) else {
            continue;
        };
        let changed = std::sync::Arc::new(changed);
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        let taken = store.update_profile_blocker_sites(
            storage,
            now.revision(),
            changed.clone(),
            Box::new(move |outcome| {
                let _ = send.try_send(outcome);
            }),
        );
        match taken
            .then(|| receive.recv_timeout(super::STORE_ANSWERS_IN).ok())
            .flatten()
        {
            Some(BlockerSiteUpdateOutcome::Updated(value)) => now = value,
            _ => return Err(CloudError::Local),
        }
        count += 1;
    }
    Ok(count)
}
