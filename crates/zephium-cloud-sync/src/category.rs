//! The six parts of a backup, and the one way each is written so that the same
//! content always gives the same bytes.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Bookmarks,
    Passwords,
    Settings,
    Spaces,
    Adblock,
    Extensions,
}

impl Category {
    pub const ALL: [Self; 6] = [
        Self::Bookmarks,
        Self::Passwords,
        Self::Settings,
        Self::Spaces,
        Self::Adblock,
        Self::Extensions,
    ];

    /// Its folder in the backup.
    pub fn folder(self) -> &'static str {
        match self {
            Self::Bookmarks => "bookmarks",
            Self::Passwords => "passwords",
            Self::Settings => "settings",
            Self::Spaces => "spaces",
            Self::Adblock => "adblock",
            Self::Extensions => "extensions",
        }
    }

    /// The one file in that folder.
    pub fn file(self) -> &'static str {
        match self {
            Self::Bookmarks => "bookmarks.json",
            Self::Passwords => "vault.zenc",
            Self::Settings => "settings.json",
            Self::Spaces => "spaces.json",
            Self::Adblock => "adblock.json",
            Self::Extensions => "extensions.json",
        }
    }

    /// What nobody wants to lose to an empty computer.
    pub fn precious(self) -> bool {
        matches!(self, Self::Bookmarks | Self::Passwords)
    }
}

/// What a category held: which content, and how many things.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fingerprint {
    pub sha256: String,
    pub items: u64,
}

impl Fingerprint {
    /// Of a category's own content, before any encryption: a vault is sealed
    /// with a new nonce each time and would never look the same twice.
    pub fn of(content: &Value, items: u64) -> Self {
        Self {
            sha256: digest(&canonical(content)),
            items,
        }
    }
}

pub fn digest(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
}

/// JSON with every object's keys in order, whatever order a map keeps them in.
/// Lists stay as they are: their order is content.
pub fn canonical(value: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    write(value, &mut out);
    out
}

fn write(value: &Value, out: &mut Vec<u8>) {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_unstable();
            out.push(b'{');
            for (at, key) in keys.into_iter().enumerate() {
                if at > 0 {
                    out.push(b',');
                }
                write(&Value::String(key.clone()), out);
                out.push(b':');
                write(map.get(key).unwrap_or(&Value::Null), out);
            }
            out.push(b'}');
        }
        Value::Array(list) => {
            out.push(b'[');
            for (at, item) in list.iter().enumerate() {
                if at > 0 {
                    out.push(b',');
                }
                write(item, out);
            }
            out.push(b']');
        }
        plain => out.extend_from_slice(plain.to_string().as_bytes()),
    }
}
