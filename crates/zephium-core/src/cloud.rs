//! A Space as a backup holds it: by name, since ids mean nothing on another
//! computer, with what the person arranged in it and nothing they only
//! browsed.

use serde::{Deserialize, Serialize};

use crate::ids::{ProfileId, SpaceId};
use crate::spaces::SpaceLook;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudNode {
    Folder {
        name: String,
        children: Vec<CloudNode>,
    },
    Tab {
        url: String,
        title: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CloudSpace {
    pub profile: String,
    /// Whether that is the profile Zephium itself began with, which may have
    /// another name on another computer.
    #[serde(default)]
    pub main: bool,
    pub name: String,
    #[serde(default)]
    pub look: SpaceLook,
    #[serde(default)]
    pub essentials: Vec<CloudNode>,
    #[serde(default)]
    pub pinned: Vec<CloudNode>,
}

/// A Space there is here, and where it keeps its own data.
#[derive(Clone, Debug, PartialEq)]
pub struct CloudPlace {
    pub space: CloudSpace,
    pub profile_id: ProfileId,
    pub space_id: SpaceId,
    pub storage: ProfileId,
}

/// What putting Spaces back came to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CloudRestored {
    /// How many things were added.
    pub added: u32,
    /// Where each Space that was asked for keeps its data, in the same order:
    /// never one place for two of them. None for one that could not be made.
    pub storages: Vec<Option<ProfileId>>,
}

/// Folders deeper than this are no arrangement a person made.
pub const MAX_DEPTH: usize = 16;

/// How many tabs there are among `nodes`.
pub fn tabs(nodes: &[CloudNode]) -> usize {
    nodes
        .iter()
        .map(|node| match node {
            CloudNode::Tab { .. } => 1,
            CloudNode::Folder { children, .. } => tabs(children),
        })
        .sum()
}
