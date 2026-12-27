//! What stays on this computer between runs. The keys to Drive, the passphrase
//! and what was backed up last lie sealed for this Windows user; only the
//! choices made on the page are plain.

use std::collections::BTreeSet;
use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use zephium_cloud_sync::{Account, Category, CloudError, Layout, SyncedState, Tokens};
use zephium_credentials::dpapi::{
    protect_current_user, unprotect_current_user, EncryptedSecret, Zeroizing,
};

const KEYS: (&str, &[u8]) = ("keys.bin", b"zephium-cloud-keys");
const STATE: (&str, &[u8]) = ("state.bin", b"zephium-cloud-state");
const PHRASE: (&str, &[u8]) = ("phrase.bin", b"zephium-cloud-phrase");
const CHOICES: &str = "choices.json";

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Signed {
    pub account: Account,
    pub tokens: Tokens,
}

/// Why nothing is backed up by itself until the person has chosen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Hold {
    /// Drive had a backup before this computer ever made one.
    Found {
        version: String,
        device: String,
        saved_at: i64,
    },
    /// These are empty here and not in the backup.
    Emptied(BTreeSet<Category>),
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct State {
    pub synced: SyncedState,
    pub layout: Layout,
    /// What the vault looked like, sealed, when it was last backed up.
    pub vault_look: String,
    /// The person knows of what Drive held before: there was nothing, or they
    /// chose. Until then this computer writes over none of it by itself.
    pub settled: bool,
    pub hold: Option<Hold>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Choices {
    pub auto: bool,
    pub off: BTreeSet<Category>,
}

impl Default for Choices {
    fn default() -> Self {
        Self {
            auto: true,
            off: BTreeSet::new(),
        }
    }
}

pub(super) struct Keep(pub PathBuf);

impl Keep {
    fn write(&self, name: &str, bytes: &[u8]) -> Result<(), CloudError> {
        std::fs::create_dir_all(&self.0).map_err(|_| CloudError::Local)?;
        crate::data_export::write_export(&self.0.join(name), bytes).map_err(|_| CloudError::Local)
    }

    fn seal(&self, (name, purpose): (&str, &[u8]), plain: &[u8]) -> Result<(), CloudError> {
        let sealed = protect_current_user(plain, purpose).map_err(|_| CloudError::Local)?;
        self.write(name, &sealed.into_bytes())
    }

    fn unseal(&self, (name, purpose): (&str, &[u8])) -> Option<Zeroizing<Vec<u8>>> {
        let sealed = EncryptedSecret::from_bytes(std::fs::read(self.0.join(name)).ok()?).ok()?;
        unprotect_current_user(&sealed, purpose).ok()
    }

    fn put<T: Serialize>(&self, at: (&str, &[u8]), value: &T) -> Result<(), CloudError> {
        let plain = Zeroizing::new(serde_json::to_vec(value).map_err(|_| CloudError::Local)?);
        self.seal(at, &plain)
    }

    fn get<T: DeserializeOwned>(&self, at: (&str, &[u8])) -> Option<T> {
        serde_json::from_slice(&self.unseal(at)?).ok()
    }

    fn remove(&self, name: &str) {
        let _ = std::fs::remove_file(self.0.join(name));
    }

    pub fn signed(&self) -> Option<Signed> {
        self.get(KEYS)
    }

    pub fn sign(&self, signed: &Signed) -> Result<(), CloudError> {
        self.put(KEYS, signed)
    }

    pub fn state(&self) -> State {
        self.get(STATE).unwrap_or_default()
    }

    pub fn set_state(&self, state: &State) -> Result<(), CloudError> {
        self.put(STATE, state)
    }

    pub fn phrase(&self) -> Option<Zeroizing<String>> {
        String::from_utf8(self.unseal(PHRASE)?.to_vec())
            .ok()
            .map(Zeroizing::new)
    }

    pub fn has_phrase(&self) -> bool {
        self.0.join(PHRASE.0).is_file()
    }

    pub fn set_phrase(&self, phrase: Option<&str>) -> Result<(), CloudError> {
        match phrase {
            Some(phrase) => self.seal(PHRASE, phrase.as_bytes()),
            None => {
                self.remove(PHRASE.0);
                Ok(())
            }
        }
    }

    pub fn choices(&self) -> Choices {
        std::fs::read(self.0.join(CHOICES))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn choose(&self, choices: &Choices) -> Result<(), CloudError> {
        let bytes = serde_json::to_vec(choices).map_err(|_| CloudError::Local)?;
        self.write(CHOICES, &bytes)
    }

    /// Signed out: nothing that opens or names the account stays.
    pub fn forget(&self) {
        for name in [KEYS.0, STATE.0, PHRASE.0] {
            self.remove(name);
        }
    }
}
