//! What each category holds on this computer: its bytes for the backup, and
//! the fingerprint that tells whether it changed. Merely browsing changes
//! neither, and a private window is in none of it.

use serde_json::{json, Map, Value};
use zephium_cloud_sync::{canonical, Category, Fingerprint};
use zephium_core::blocker::BlockerSitePreferences;
use zephium_core::bookmarks::{BookmarkNode, BookmarkReply, BookmarkRequest};
use zephium_core::cloud::{tabs, CloudNode, CloudPlace, CloudSpace};
use zephium_core::ids::ProfileId;
use zephium_core::ports::store::{BlockerSiteLoadOutcome, Store as _};
use zephium_store::SqliteStore;

use super::Host;

/// Preferences that are about this computer, or that must not be switched by a
/// file: what outside agents may do, how pages leave the device and which of
/// Windows' own protections are on.
const NOT_PORTABLE: &[&str] = &[
    "onboarding",
    "notice.seen-version",
    "notice.security-dismissed",
    "sidebar.width",
    "peek.frame",
    "ui.newtab-image",
    "ui.newtab-bg-id",
    "ui.newtab-bg-kind",
    "ui.newtab-addon-id",
    "network.proxy",
    "network.proxy-address",
    "privacy.smartscreen",
    "mcp.enabled",
    "mcp.port",
    "mcp.space",
    "mcp.allow-js",
    "mcp.auto-start",
    "mcp.devtools",
    "mcp.devtools-sites",
];

pub(super) fn portable(key: &str) -> bool {
    zephium_core::preferences::KEYS.contains(&key) && !NOT_PORTABLE.contains(&key)
}

pub(super) struct Content {
    pub print: Fingerprint,
    pub bytes: Vec<u8>,
}

fn plain(value: &Value, items: usize) -> Content {
    let bytes = canonical(value);
    Content {
        print: Fingerprint {
            sha256: zephium_cloud_sync::digest(&bytes),
            items: items as u64,
        },
        bytes,
    }
}

/// Reads a category that needs no key. `None` when the store did not answer:
/// that is not the same as holding nothing.
pub(super) fn read(
    category: Category,
    store: &SqliteStore,
    host: &dyn Host,
    places: &[CloudPlace],
) -> Option<Content> {
    match category {
        Category::Bookmarks => bookmarks(store, places),
        Category::Settings => Some(settings(store)),
        Category::Spaces => spaces(places),
        Category::Adblock => adblock(store, places),
        Category::Extensions => Some(extensions(host, places)),
        Category::Passwords => None,
    }
}

fn bookmarks(store: &SqliteStore, places: &[CloudPlace]) -> Option<Content> {
    let mut items = 0;
    let mut spaces = Vec::new();
    for place in places {
        let BookmarkReply::Nodes(nodes) = store.bookmarks(place.storage, BookmarkRequest::All)
        else {
            return None;
        };
        items += nodes.iter().filter(|node| !node.is_folder()).count();
        spaces.push(json!({
            "profile": place.space.profile,
            "main": place.space.main,
            "name": place.space.name,
            "nodes": tree(&nodes),
        }));
    }
    Some(plain(&json!({ "schema": 1, "spaces": spaces }), items))
}

fn tree(nodes: &[BookmarkNode]) -> Value {
    let mut below: std::collections::HashMap<Option<i64>, Vec<&BookmarkNode>> = Default::default();
    for node in nodes {
        below.entry(node.parent).or_default().push(node);
    }
    fn at(
        parent: Option<i64>,
        below: &std::collections::HashMap<Option<i64>, Vec<&BookmarkNode>>,
        depth: usize,
    ) -> Value {
        // The store nests far less deep.
        let nodes = below.get(&parent).filter(|_| depth < 64);
        Value::Array(
            nodes
                .into_iter()
                .flatten()
                .map(|node| match &node.url {
                    Some(url) => json!({ "title": node.title, "url": url }),
                    None => json!({
                        "title": node.title,
                        "children": at(Some(node.id), below, depth + 1),
                    }),
                })
                .collect(),
        )
    }
    at(None, &below, 0)
}

fn settings(store: &SqliteStore) -> Content {
    let values: Map<String, Value> = zephium_core::preferences::KEYS
        .iter()
        .filter(|key| portable(key))
        .filter_map(|key| Some(((*key).to_owned(), store.app_setting(key)?.into())))
        .collect();
    let items = values.len();
    plain(&json!({ "schema": 1, "values": values }), items)
}

fn spaces(places: &[CloudPlace]) -> Option<Content> {
    let spaces: Vec<&CloudSpace> = places.iter().map(|place| &place.space).collect();
    let items: usize = spaces
        .iter()
        .map(|space| 1 + tabs(&space.essentials) + tabs(&space.pinned))
        .sum();
    let whole = json!({ "schema": 1, "spaces": serde_json::to_value(&spaces).ok()? });
    // A pinned tab changes its title and page all day long. For the question
    // whether the arrangement changed, it is the site that counts.
    fn sites(nodes: &[CloudNode]) -> Value {
        nodes
            .iter()
            .map(|node| match node {
                CloudNode::Folder { name, children } => {
                    json!({ "folder": name, "children": sites(children) })
                }
                CloudNode::Tab { url, .. } => url::Url::parse(url)
                    .ok()
                    .and_then(|url| url.host_str().map(str::to_owned))
                    .into(),
            })
            .collect()
    }
    let still: Vec<Value> = spaces
        .iter()
        .map(|space| {
            json!({
                "profile": space.profile,
                "name": space.name,
                "look": space.look,
                "essentials": sites(&space.essentials),
                "pinned": sites(&space.pinned),
            })
        })
        .collect();
    Some(Content {
        print: Fingerprint::of(&Value::Array(still), items as u64),
        bytes: canonical(&whole),
    })
}

/// A Space's own site rules, waited for.
pub(super) fn site_rules(
    store: &SqliteStore,
    storage: ProfileId,
) -> Option<std::sync::Arc<BlockerSitePreferences>> {
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    store
        .load_profile_blocker_sites(
            storage,
            Box::new(move |outcome| {
                let _ = send.try_send(outcome);
            }),
        )
        .then(|| receive.recv_timeout(super::STORE_ANSWERS_IN).ok())
        .flatten()
        .and_then(|outcome| match outcome {
            BlockerSiteLoadOutcome::Loaded(rules) => Some(rules),
            _ => None,
        })
}

fn adblock(store: &SqliteStore, places: &[CloudPlace]) -> Option<Content> {
    let mut items = 0;
    let mut spaces = Vec::new();
    for place in places {
        let rules = site_rules(store, place.storage)?;
        let paused: Vec<&str> = rules.paused_sites().map(|site| site.as_str()).collect();
        items += paused.len() + rules.hides().len();
        spaces.push(json!({
            "profile": place.space.profile,
            "main": place.space.main,
            "name": place.space.name,
            "exceptions": paused,
            "hidden": rules.hides().iter().map(|hide| json!({
                "site": hide.site.as_str(),
                "selector": hide.selector,
                "label": hide.label,
                "enabled": hide.enabled,
            })).collect::<Vec<_>>(),
        }));
    }
    Some(plain(&json!({ "schema": 1, "spaces": spaces }), items))
}

/// An extension as a list names it: enough to install it again by hand.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub(crate) struct ListedExtension {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub enabled: bool,
}

fn extensions(host: &dyn Host, places: &[CloudPlace]) -> Content {
    let mut items = 0;
    // An update installs itself and is no reason for a backup.
    let mut still = Vec::new();
    let mut spaces = Vec::new();
    for place in places {
        let mut listed = host.extensions(place.storage);
        listed.sort_unstable();
        items += listed.len();
        still.push(json!({
            "profile": place.space.profile,
            "main": place.space.main,
            "name": place.space.name,
            "extensions": listed.iter().map(|one| json!([one.id, one.enabled])).collect::<Vec<_>>(),
        }));
        spaces.push(json!({
            "profile": place.space.profile,
            "main": place.space.main,
            "name": place.space.name,
            "extensions": listed,
        }));
    }
    Content {
        print: Fingerprint::of(&Value::Array(still), items as u64),
        bytes: canonical(&json!({ "schema": 1, "spaces": spaces })),
    }
}
