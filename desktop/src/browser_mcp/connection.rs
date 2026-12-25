//! The file the stdio bridge finds the server by, and all Zephium keeps of
//! who may use it: whether the server is on, its port, the token for apps the
//! person sets up by hand, and one entry for each connected app. Tokens are
//! sealed for this Windows account and are in no other file. An app that
//! signed in by address keeps its token itself, so only its hash is here. No
//! error names what was read.

use std::collections::HashMap;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
#[cfg(windows)]
use zephium_browser_mcp::bridge::{Connection, Problem};
use zephium_browser_mcp::{Grant, Token, TokenHash, MANUAL};
#[cfg(windows)]
use zephium_core::preferences::mcp_port;
use zephium_core::preferences::MCP_PORT;
use zephium_credentials::dpapi::{protect_current_user, unprotect_current_user, EncryptedSecret};

const VERSION: u32 = 1;
const PURPOSE: &[u8] = b"zephium:browser-mcp:token:v1";
const DIRECTORY: &str = "browser-mcp";
const NAME: &str = "connection.json";
const MAX_BYTES: u64 = 64 * 1024;
pub(super) const MAX_APPS: usize = 32;
const MAX_ID_BYTES: usize = 32;
const MAX_NAME_CHARS: usize = 40;
const DAY: u64 = 24 * 60 * 60;
/// An app that signed in by address and was not seen for this long is
/// forgotten: nobody misses it, and its token would work for ever.
const FORGOTTEN_AFTER: u64 = 30 * DAY;
/// No agent starts Zephium again within this many seconds of its closing.
#[cfg(windows)]
const STAYS_CLOSED: u64 = 60;
/// A bridge may be reading the file just as it is replaced.
const REPLACE_ATTEMPTS: u32 = 5;
const REPLACE_PAUSE: std::time::Duration = std::time::Duration::from_millis(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Trouble {
    /// Nothing was ever kept here.
    Missing,
    /// The file is damaged, or sealed for another Windows account.
    Unreadable,
    /// The disk or the sealing failed.
    Failed,
}

/// A connected app. Without `Debug`, since the hash is kept like a secret.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct AppRecord {
    pub(super) id: String,
    pub(super) name: String,
    /// It signed in by address, rather than being connected here.
    #[serde(default)]
    pub(super) by_address: bool,
    hash: String,
    /// For the bridge that the app starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sealed: Option<String>,
    /// Unix seconds, as is the next one.
    #[serde(default)]
    pub(super) created: u64,
    #[serde(default)]
    pub(super) last_used: Option<u64>,
}

impl AppRecord {
    fn is_sound(&self) -> bool {
        is_app_id(&self.id)
            && self.id != MANUAL
            && !self.name.is_empty()
            && self.name.chars().count() <= MAX_NAME_CHARS
            && TokenHash::parse(&self.hash).is_some()
    }

    fn token(&self) -> Option<Token> {
        let token = unsealed(self.sealed.as_deref()?).ok()?;
        (TokenHash::parse(&self.hash)? == TokenHash::of(&token)).then_some(token)
    }

    fn grant(&self) -> Option<Grant> {
        Some(Grant {
            id: self.id.clone(),
            name: Some(self.name.clone()),
            hash: TokenHash::parse(&self.hash)?,
        })
    }
}

/// How an app is named in the file, in its own settings and to the bridge.
pub(super) fn is_app_id(id: &str) -> bool {
    (1..=MAX_ID_BYTES).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

const fn yes() -> bool {
    true
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Record {
    version: u32,
    /// The person has the server switched on.
    enabled: bool,
    port: u16,
    token: String,
    /// A connected app that needs Zephium may start it.
    #[serde(default = "yes")]
    auto_start: bool,
    /// Zephium could not listen at the port when it last tried to.
    #[serde(default)]
    down: bool,
    /// When Zephium closed, in Unix seconds, until it runs again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    closed: Option<u64>,
    #[serde(default)]
    pub(super) apps: Vec<AppRecord>,
}

/// Why an app was not added.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NotAdded {
    TooMany,
    /// No randomness, or it could not be sealed.
    Failed,
}

impl Record {
    fn new(port: u16, token: &Token) -> Result<Self, Trouble> {
        Ok(Self {
            version: VERSION,
            enabled: false,
            port,
            token: sealed(token)?,
            auto_start: true,
            down: false,
            closed: None,
            apps: Vec::new(),
        })
    }

    /// The token for apps the person sets up by hand.
    pub(super) fn manual(&self) -> Result<Token, Trouble> {
        unsealed(&self.token)
    }

    fn place_for(&mut self, id: &str) -> Result<(), NotAdded> {
        self.apps.retain(|app| app.id != id);
        if self.apps.len() >= MAX_APPS {
            return Err(NotAdded::TooMany);
        }
        Ok(())
    }

    /// Lets the app `id` in with a token of its own. One that works already
    /// stays, and then the answer is `false`.
    pub(super) fn connect(&mut self, id: &str, name: &str, now: u64) -> Result<bool, NotAdded> {
        let known = self.apps.iter().find(|app| app.id == id);
        if known.is_some_and(|app| app.token().is_some()) {
            return Ok(false);
        }
        self.place_for(id)?;
        let token = Token::generate().ok_or(NotAdded::Failed)?;
        self.apps.push(AppRecord {
            id: id.to_owned(),
            name: name.chars().take(MAX_NAME_CHARS).collect(),
            by_address: false,
            hash: TokenHash::of(&token).to_text(),
            sealed: Some(sealed(&token).map_err(|_| NotAdded::Failed)?),
            created: now,
            last_used: None,
        });
        Ok(true)
    }

    /// Lets an app in that signed in by address and has its token already.
    pub(super) fn keep(&mut self, grant: &Grant, now: u64) -> Result<bool, NotAdded> {
        let kept = AppRecord {
            id: grant.id.clone(),
            name: grant.name.clone().unwrap_or_default(),
            by_address: true,
            hash: grant.hash.to_text(),
            sealed: None,
            created: now,
            last_used: None,
        };
        if !kept.is_sound() {
            return Err(NotAdded::Failed);
        }
        self.place_for(&grant.id)?;
        self.apps.push(kept);
        Ok(true)
    }

    /// Whether it was there.
    pub(super) fn remove(&mut self, id: &str) -> bool {
        let before = self.apps.len();
        self.apps.retain(|app| app.id != id);
        self.apps.len() != before
    }

    /// Takes over when each app was `seen`, to the day, and forgets those by
    /// address that nobody used for a month.
    pub(super) fn tidy(&mut self, seen: &HashMap<String, u64>, now: u64) {
        for app in &mut self.apps {
            let Some(seen) = seen.get(&app.id) else {
                continue;
            };
            if app
                .last_used
                .is_none_or(|last| seen.saturating_sub(last) >= DAY)
            {
                app.last_used = Some(*seen);
            }
        }
        self.apps.retain(|app| {
            let last = [app.last_used, seen.get(&app.id).copied(), Some(app.created)];
            let last = last.into_iter().flatten().max().unwrap_or_default();
            !app.by_address || now.saturating_sub(last) < FORGOTTEN_AFTER
        });
    }

    /// What the server lets in.
    pub(super) fn grants(manual: &Token, apps: &[AppRecord]) -> Vec<Grant> {
        let apps = apps.iter().filter_map(AppRecord::grant);
        std::iter::once(Grant::manual(TokenHash::of(manual)))
            .chain(apps)
            .collect()
    }
}

#[derive(Clone)]
pub(super) struct ConnectionFile {
    path: PathBuf,
}

impl ConnectionFile {
    /// Creates nothing.
    pub(super) fn of(data_dir: &Path) -> Self {
        Self {
            path: data_dir.join(DIRECTORY).join(NAME),
        }
    }

    /// Changes what is kept, and writes it when that made a difference. What
    /// `change` does not touch stays as it was. Only one task may do this.
    pub(super) fn edit<T>(
        &self,
        change: impl FnOnce(&mut Record) -> T,
    ) -> Result<(Record, T), Trouble> {
        self.write_changed(self.read()?, true, change)
    }

    /// The same, with a new file when there is none.
    pub(super) fn edit_or_create<T>(
        &self,
        change: impl FnOnce(&mut Record) -> T,
    ) -> Result<(Record, T), Trouble> {
        match self.read() {
            Err(Trouble::Missing) => {
                let token = Token::generate().ok_or(Trouble::Failed)?;
                self.write_changed(Record::new(MCP_PORT, &token)?, false, change)
            }
            read => self.write_changed(read?, true, change),
        }
    }

    fn write_changed<T>(
        &self,
        before: Record,
        kept: bool,
        change: impl FnOnce(&mut Record) -> T,
    ) -> Result<(Record, T), Trouble> {
        let mut record = before.clone();
        let result = change(&mut record);
        if !kept || record != before {
            self.write(&record)?;
        }
        Ok((record, result))
    }

    /// Keeps a new token for apps set up by hand. It also repairs a file that
    /// cannot be read, which then holds no app any more.
    pub(super) fn renew(&self, port: u16, token: &Token) -> Result<Record, Trouble> {
        let mut record = match self.read() {
            Ok(record) => record,
            Err(Trouble::Missing | Trouble::Unreadable) => Record::new(port, token)?,
            Err(Trouble::Failed) => return Err(Trouble::Failed),
        };
        record.token = sealed(token)?;
        self.write(&record)?;
        Ok(record)
    }

    pub(super) fn read(&self) -> Result<Record, Trouble> {
        let file = std::fs::File::open(&self.path).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => Trouble::Missing,
            _ => Trouble::Failed,
        })?;
        let mut text = Vec::new();
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut text)
            .map_err(|_| Trouble::Failed)?;
        if text.len() as u64 > MAX_BYTES {
            return Err(Trouble::Unreadable);
        }
        let mut record = serde_json::from_slice::<Record>(&text)
            .ok()
            .filter(|record| record.version == VERSION)
            .ok_or(Trouble::Unreadable)?;
        let mut seen = std::collections::HashSet::new();
        record
            .apps
            .retain(|app| app.is_sound() && seen.insert(app.id.clone()));
        record.apps.truncate(MAX_APPS);
        Ok(record)
    }

    fn write(&self, record: &Record) -> Result<(), Trouble> {
        let text = serde_json::to_vec(record).map_err(|_| Trouble::Failed)?;
        // It could not be read again.
        if text.len() as u64 > MAX_BYTES {
            return Err(Trouble::Failed);
        }
        replace(&self.path, &text).map_err(|_| Trouble::Failed)
    }
}

/// What a bridge reads. There is none where the server never runs.
#[cfg(windows)]
impl ConnectionFile {
    /// What a bridge needs that works for `app`, or for an app set up by hand.
    pub(super) fn connection(&self, app: Option<&str>) -> Result<Connection, Problem> {
        let record = match (self.read(), app) {
            (Ok(record), _) => record,
            (Err(Trouble::Missing), Some(_)) => return Err(Problem::Disconnected),
            (Err(Trouble::Missing), None) => return Err(Problem::Disabled),
            (Err(Trouble::Unreadable | Trouble::Failed), _) => return Err(Problem::Unreadable),
        };
        let token = match app {
            Some(id) => match record.apps.iter().find(|app| app.id == id) {
                // One by address starts no bridge, so nobody calls it that.
                Some(app) if !app.by_address => app.token().ok_or(Problem::Unreadable),
                _ => return Err(Problem::Disconnected),
            },
            None => record.manual().map_err(|_| Problem::Unreadable),
        };
        if !record.enabled {
            return Err(Problem::Disabled);
        }
        if mcp_port(&record.port.to_string()).is_none() {
            return Err(Problem::Unreadable);
        }
        Ok(Connection {
            url: address(record.port),
            token: token?,
        })
    }

    /// Whether an agent that finds Zephium closed may start it.
    pub(super) fn may_start(&self) -> bool {
        self.read()
            .is_ok_and(|record| record.enabled && record.auto_start)
    }

    /// Whether the Zephium that runs has no server, though it should.
    pub(super) fn is_down(&self) -> bool {
        self.read().is_ok_and(|record| record.down)
    }

    /// Whether the person closed Zephium so short a time ago that it must not
    /// come back by itself. A clock that was set back is no reason.
    pub(super) fn was_just_closed(&self, now: u64) -> bool {
        self.read()
            .ok()
            .and_then(|record| now.checked_sub(record.closed?))
            .is_some_and(|since| since < STAYS_CLOSED)
    }
}

impl Record {
    pub(super) fn turn(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// The server is at `port`, or would be but for whoever has it.
    pub(super) fn listen(&mut self, port: u16, down: bool) {
        self.port = port;
        self.down = down;
    }

    /// Zephium runs again.
    pub(super) fn open(&mut self) {
        self.closed = None;
    }

    /// Zephium closes. The next start may find the port free.
    pub(super) fn close(&mut self, now: u64) {
        self.closed = Some(now);
        self.down = false;
    }

    pub(super) fn set_auto_start(&mut self, auto_start: bool) {
        self.auto_start = auto_start;
    }
}

/// Writes beside the file and moves over it, so a reader finds the old text
/// or the new one and never a part.
fn replace(path: &Path, text: &[u8]) -> io::Result<()> {
    let directory = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(text)?;
    file.as_file().sync_all()?;
    let mut attempt = 1;
    loop {
        match file.persist(path) {
            Ok(_) => return Ok(()),
            Err(error) if attempt < REPLACE_ATTEMPTS => {
                attempt += 1;
                file = error.file;
                std::thread::sleep(REPLACE_PAUSE);
            }
            Err(error) => return Err(error.error),
        }
    }
}

fn sealed(token: &Token) -> Result<String, Trouble> {
    protect_current_user(token.expose().as_bytes(), PURPOSE)
        .map(|sealed| STANDARD.encode(sealed.as_bytes()))
        .map_err(|_| Trouble::Failed)
}

fn unsealed(text: &str) -> Result<Token, Trouble> {
    let sealed = STANDARD
        .decode(text)
        .ok()
        .and_then(|bytes| EncryptedSecret::from_bytes(bytes).ok())
        .ok_or(Trouble::Unreadable)?;
    let plain = unprotect_current_user(&sealed, PURPOSE).map_err(|_| Trouble::Unreadable)?;
    std::str::from_utf8(&plain)
        .ok()
        .and_then(Token::parse)
        .ok_or(Trouble::Unreadable)
}

pub(super) fn address(port: u16) -> String {
    format!("http://127.0.0.1:{port}/mcp")
}

#[cfg(all(test, windows))]
#[path = "connection_tests.rs"]
mod tests;
