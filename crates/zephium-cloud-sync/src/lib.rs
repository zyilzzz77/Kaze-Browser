//! Cloud & Sync without a window, a browser or a store: signing in to Google,
//! the backup folder in the person's own Drive, what tells a change from none,
//! and the vault only they can open.
//!
//! What a category holds and how it is written back is the application's. This
//! crate is handed bytes and fingerprints. Nothing here logs an address, a
//! token or any content.

mod backup;
mod category;
mod detect;
mod drive;
mod error;
mod http;
mod oauth;
mod snapshot;
mod vault;

#[cfg(any(test, feature = "testing"))]
pub mod google;
#[cfg(test)]
mod tests;

pub use backup::{
    folder_name, version_of, Backup, Entry, Layout, Manifest, Payload, Step, Target, MANIFEST_FILE,
    MAX_PAYLOAD,
};
pub use category::{canonical, digest, Category, Fingerprint};
pub use detect::{guarded, Gate, Outcome, Pass, SyncDiff, SyncedState, COOLDOWN};
pub use error::CloudError;
pub use http::{Endpoints, Http, Route};
pub use oauth::{
    exchange, profile, refresh, revoke, Account, Credentials, Loopback, Pkce, Tokens, SCOPES,
    SIGN_IN_FOR,
};
pub use snapshot::Snapshots;
pub use vault::{open, seal, MIN_PASSPHRASE};
