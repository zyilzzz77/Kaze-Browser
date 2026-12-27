//! What Cloud & Sync reads of the Spaces and puts back. Private windows are
//! not among them, and a restore never takes a Space away: its cookies and
//! logins would go with it.

use super::*;

use std::collections::{HashMap, HashSet};

use zephium_core::cloud::{CloudNode, CloudPlace, CloudRestored, CloudSpace, MAX_DEPTH};
use zephium_core::item::{Item, ItemKind, TabContent};
use zephium_core::profiles::{profile_name, ProfileAvatar, ProfileKind};
use zephium_core::spaces::space_name;

impl Shell {
    /// Every Space of every profile that keeps anything.
    pub(super) fn cloud_places(&self) -> Vec<CloudPlace> {
        let mut places = Vec::new();
        for profile in self.profiles.iter() {
            if profile.kind == ProfileKind::Incognito {
                continue;
            }
            for id in self.spaces.of(profile.id) {
                let Some(space) = self.spaces.get(id) else {
                    continue;
                };
                places.push(CloudPlace {
                    space: CloudSpace {
                        profile: profile.name.clone(),
                        main: profile.kind == ProfileKind::Default,
                        name: space.name.clone(),
                        look: space.look.clone(),
                        essentials: self
                            .cloud_nodes(self.items.roots(Placement::Favorites { space: id }), 0),
                        pinned: self.cloud_nodes(self.items.roots(pinned(id)), 0),
                    },
                    profile_id: profile.id,
                    space_id: id,
                    storage: space.storage_profile,
                });
            }
        }
        places
    }

    fn cloud_nodes(&self, ids: &[ItemId], depth: usize) -> Vec<CloudNode> {
        if depth > MAX_DEPTH {
            return Vec::new();
        }
        ids.iter()
            .filter_map(|id| {
                let item = self.items.get(*id)?;
                match &item.kind {
                    ItemKind::Folder { name } => Some(CloudNode::Folder {
                        name: name.clone(),
                        children: self.cloud_nodes(self.items.children(*id), depth + 1),
                    }),
                    ItemKind::Tab(tab) if tab.content == TabContent::Web => {
                        let url = tab.url.as_ref()?;
                        zephium_core::navigation::external_target(url.as_str())?;
                        Some(CloudNode::Tab {
                            url: url.to_string(),
                            title: tab.title.clone(),
                        })
                    }
                    ItemKind::Tab(_) => None,
                }
            })
            .collect()
    }

    /// Puts Spaces back, and says where each is. Those that are missing are
    /// made, with their profile. No two share a place, whatever their names:
    /// a profile's logins are never put with another's. With `replace` a Space holds what the backup's did and
    /// looks as it did: other tabs it kept move to its open ones, so no page is
    /// lost.
    pub(super) fn restore_cloud_spaces(
        &mut self,
        spaces: &[CloudSpace],
        replace: bool,
    ) -> CloudRestored {
        let mut added = 0u32;
        let mut storages = Vec::with_capacity(spaces.len());
        let profiles: HashSet<String> = spaces
            .iter()
            .filter_map(|space| profile_name(&space.profile))
            .collect();
        let mut seen: HashMap<(String, String), usize> = HashMap::new();
        for wanted in spaces {
            let found = profile_name(&wanted.profile)
                .zip(space_name(&wanted.name))
                .and_then(|names| {
                    let count = seen.entry(names.clone()).or_default();
                    let nth = *count;
                    *count += 1;
                    self.cloud_space(wanted, &names, nth, &profiles)
                });
            storages.push(found.and_then(|(id, _)| Some(self.spaces.get(id)?.storage_profile)));
            let Some((id, made)) = found else {
                continue;
            };
            added = added.saturating_add(u32::from(made));
            if replace && !made && wanted.look.valid() {
                let _ = self.spaces.update(id, &wanted.name, wanted.look.clone());
            }
            for (placement, nodes) in [
                (Placement::Favorites { space: id }, &wanted.essentials),
                (pinned(id), &wanted.pinned),
            ] {
                if replace {
                    self.set_aside(placement, id, nodes);
                }
                let mut kept = self.kept_addresses(self.items.roots(placement));
                added = added.saturating_add(self.keep_nodes(placement, None, nodes, &mut kept, 0));
            }
        }
        let _ = self.commit(Vec::new());
        // The store takes nothing for a Space it does not know, and its
        // bookmarks and logins are written next.
        self.persist();
        self.project_items();
        CloudRestored { added, storages }
    }

    /// The Space of those names, the `nth` one if several have them, made if
    /// need be. The profile Zephium began with stands for the other computer's
    /// own, unless another profile of the backup has its name.
    fn cloud_space(
        &mut self,
        wanted: &CloudSpace,
        (profile, name): &(String, String),
        nth: usize,
        profiles: &HashSet<String>,
    ) -> Option<(SpaceId, bool)> {
        let mut homes: Vec<ProfileId> = self
            .profiles
            .iter()
            .filter(|here| here.kind != ProfileKind::Incognito && here.name == *profile)
            .map(|here| here.id)
            .collect();
        if homes.is_empty() && wanted.main {
            homes.extend(
                self.profiles
                    .iter()
                    .find(|here| {
                        here.kind == ProfileKind::Default && !profiles.contains(&here.name)
                    })
                    .map(|here| here.id),
            );
        }
        let there = homes
            .iter()
            .flat_map(|home| self.spaces.of(*home))
            .filter(|id| {
                self.spaces
                    .get(*id)
                    .is_some_and(|space| space.name == *name)
            })
            .nth(nth);
        if let Some(id) = there {
            return Some((id, false));
        }
        let look = if wanted.look.valid() {
            wanted.look.clone()
        } else {
            Default::default()
        };
        let Some(home) = homes.first().copied() else {
            let before: HashSet<ProfileId> = self.profiles.iter().map(|here| here.id).collect();
            let avatar = ProfileAvatar::initial(ProfileId::generate());
            let _ = self.operation_create_profile(profile, avatar, None, false);
            let made = self
                .profiles
                .iter()
                .find(|here| !before.contains(&here.id))?
                .id;
            // It comes with a Space, which becomes this one.
            let id = self.spaces.of(made).first().copied()?;
            let _ = self.spaces.update(id, name, look);
            return Some((id, true));
        };
        let id = (0..8)
            .map(|_| SpaceId::generate())
            .find(|id| self.spaces.create(*id, home, name, look.clone()))?;
        let storage = self.spaces.get(id)?.storage_profile;
        if !self.initialize_new_blocker_profile(storage) {
            self.spaces.remove(id);
            return None;
        }
        Some((id, true))
    }

    fn kept_addresses(&self, ids: &[ItemId]) -> HashSet<String> {
        let mut kept = HashSet::new();
        for id in ids {
            if let Some(url) = self.items.tab(*id).and_then(|tab| tab.url.as_ref()) {
                kept.insert(url.to_string());
            }
            kept.extend(self.kept_addresses(self.items.children(*id)));
        }
        kept
    }

    /// Moves what `nodes` does not hold out of `placement`, to the open tabs.
    fn set_aside(&mut self, placement: Placement, space: SpaceId, nodes: &[CloudNode]) {
        let mut wanted = HashSet::new();
        addresses(nodes, &mut wanted);
        let mut below = self.items.roots(placement).to_vec();
        let mut folders = Vec::new();
        while let Some(id) = below.pop() {
            match self.items.get(id).map(|item| &item.kind) {
                Some(ItemKind::Folder { .. }) => {
                    folders.push(id);
                    below.extend_from_slice(self.items.children(id));
                }
                Some(ItemKind::Tab(tab))
                    if tab
                        .url
                        .as_ref()
                        .is_none_or(|url| !wanted.contains(url.as_str())) =>
                {
                    let today = Placement::Space {
                        space,
                        section: SpaceSection::Today,
                    };
                    let _ = self.items.move_tab_to_root(id, today, None);
                }
                _ => {}
            }
        }
        // Inner folders were found after the ones they lie in.
        for id in folders.into_iter().rev() {
            if self.items.children(id).is_empty() {
                let _ = self.items.remove(id);
            }
        }
    }

    fn keep_nodes(
        &mut self,
        placement: Placement,
        parent: Option<ItemId>,
        nodes: &[CloudNode],
        kept: &mut HashSet<String>,
        depth: usize,
    ) -> u32 {
        if depth > MAX_DEPTH {
            return 0;
        }
        let mut added = 0u32;
        for node in nodes {
            match node {
                CloudNode::Tab { url, title } => {
                    let Some(url) = zephium_core::navigation::external_target(url) else {
                        continue;
                    };
                    if !kept.insert(url.to_string()) {
                        continue;
                    }
                    let id = ItemId::generate();
                    added += u32::from(
                        self.items
                            .insert_unloaded_tab_in(id, parent, placement, url, title),
                    );
                }
                CloudNode::Folder { name, children } => {
                    // Essentials are a row of marks and hold no folders.
                    if matches!(placement, Placement::Favorites { .. }) {
                        added += self.keep_nodes(placement, parent, children, kept, depth + 1);
                        continue;
                    }
                    let beside = match parent {
                        Some(parent) => self.items.children(parent),
                        None => self.items.roots(placement),
                    };
                    let there = beside.iter().copied().find(|id| {
                        matches!(
                            self.items.get(*id).map(|item| &item.kind),
                            Some(ItemKind::Folder { name: other }) if other == name
                        )
                    });
                    let folder = there.or_else(|| {
                        let id = ItemId::generate();
                        let name: String = name
                            .chars()
                            .filter(|c| !c.is_control())
                            .take(zephium_core::session::MAX_SESSION_NAME_CHARS)
                            .collect();
                        self.items
                            .insert(Item {
                                id,
                                parent,
                                placement,
                                kind: ItemKind::Folder { name },
                            })
                            .then_some(id)
                    });
                    if let Some(folder) = folder {
                        added +=
                            self.keep_nodes(placement, Some(folder), children, kept, depth + 1);
                    }
                }
            }
        }
        added
    }

    /// The site rules of a Space were written past the shell: it reads them
    /// again and hands them to its pages.
    pub(super) fn reload_blocker_sites(&mut self, storage: ProfileId) {
        self.forget_blocker_sites(storage);
        self.ensure_blocker_site_preferences(storage);
    }
}

fn pinned(space: SpaceId) -> Placement {
    Placement::Space {
        space,
        section: SpaceSection::Pinned,
    }
}

fn addresses(nodes: &[CloudNode], found: &mut HashSet<String>) {
    for node in nodes {
        match node {
            CloudNode::Tab { url, .. } => {
                if let Some(url) = zephium_core::navigation::external_target(url) {
                    found.insert(url.to_string());
                }
            }
            CloudNode::Folder { children, .. } => addresses(children, found),
        }
    }
}
