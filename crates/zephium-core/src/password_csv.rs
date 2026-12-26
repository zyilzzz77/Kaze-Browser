//! Passwords carried in and out as the CSV files browsers and password
//! managers write. Everything read from a file is held in memory that is
//! wiped when dropped, and nothing here says what a row held: a file that
//! cannot be used is told by a reason, a row by a count.

use std::collections::HashMap;

use zeroize::Zeroizing;

use crate::autofill::{validate_password, validate_username, AutofillError, NormalizedOrigin};

/// Longest file read. A full vault of long passwords is far below it.
pub const MAX_PASSWORD_CSV_BYTES: u64 = 16 * 1024 * 1024;
/// Rows read past the header, and columns read in one.
const MAX_ROWS: usize = 50_000;
const MAX_COLUMNS: usize = 64;

/// The columns Chrome, Brave and Edge write and read back.
pub const EXPORT_HEADER: &str = "name,url,username,password,note\r\n";

/// Why a whole file could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasswordCsvError {
    TooLarge,
    NotText,
    /// No header names both a site and a password.
    UnknownFormat,
}

/// One usable login of a file.
pub struct ImportedLogin {
    pub origin: NormalizedOrigin,
    pub username: String,
    pub password: Zeroizing<String>,
}

/// Rows a file held that are not logins to save, by why.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SkippedRows {
    /// Notes, cards and identities a password manager keeps beside logins.
    pub other_kinds: u32,
    /// A site reached over plain HTTP, whose password is never filled.
    pub insecure: u32,
    /// No password, no usable site, or a row that does not fit the header.
    pub invalid: u32,
}

pub struct PasswordCsv {
    pub logins: Vec<ImportedLogin>,
    pub skipped: SkippedRows,
}

type Row = Vec<Zeroizing<String>>;

/// Splits RFC 4180 text into rows: quoted fields may hold commas, line breaks
/// and doubled quotes. None for a row that breaks the format, which ends at
/// its line's end; blank lines are left out.
struct Rows<'a> {
    rest: &'a str,
}

impl Rows<'_> {
    fn end_line(&mut self) {
        self.rest = match self.rest.find(['\r', '\n']) {
            Some(at) => self.rest.get(at..).unwrap_or_default(),
            None => "",
        };
        self.rest = self
            .rest
            .strip_prefix("\r\n")
            .or_else(|| self.rest.strip_prefix(['\r', '\n']))
            .unwrap_or(self.rest);
    }

    /// The quoted field `rest` starts with, past its opening quote. None when
    /// it is never closed, with `rest` left where the field began.
    fn quoted(&mut self) -> Option<Zeroizing<String>> {
        let mut value = Zeroizing::new(String::new());
        let mut rest = self.rest;
        loop {
            let at = rest.find('"')?;
            value.push_str(rest.get(..at)?);
            rest = rest.get(at + 1..)?;
            match rest.strip_prefix('"') {
                Some(more) => {
                    value.push('"');
                    rest = more;
                }
                None => {
                    self.rest = rest;
                    return Some(value);
                }
            }
        }
    }

    fn row(&mut self) -> Option<Row> {
        let mut row = Row::new();
        loop {
            let field = match self.rest.strip_prefix('"') {
                Some(rest) => {
                    self.rest = rest;
                    match self.quoted() {
                        Some(field) => field,
                        None => {
                            self.end_line();
                            return None;
                        }
                    }
                }
                None => {
                    let end = self.rest.find([',', '\r', '\n']).unwrap_or(self.rest.len());
                    let (field, rest) = self.rest.split_at(end);
                    self.rest = rest;
                    Zeroizing::new(field.to_owned())
                }
            };
            if row.len() == MAX_COLUMNS {
                self.end_line();
                return None;
            }
            row.push(field);
            if let Some(rest) = self.rest.strip_prefix(',') {
                self.rest = rest;
                continue;
            }
            let whole = self.rest.is_empty() || self.rest.starts_with(['\r', '\n']);
            self.end_line();
            return whole.then_some(row);
        }
    }
}

impl Iterator for Rows<'_> {
    type Item = Option<Row>;

    fn next(&mut self) -> Option<Self::Item> {
        self.rest = self.rest.trim_start_matches(['\r', '\n']);
        (!self.rest.is_empty()).then(|| self.row())
    }
}

/// Where a file keeps what a login needs, by its header.
struct Columns {
    width: usize,
    url: usize,
    username: Option<usize>,
    password: usize,
    /// Bitwarden lists every kind of entry and says which each is.
    kind: Option<usize>,
}

impl Columns {
    fn of(header: &Row) -> Option<Self> {
        let find = |names: &[&str]| {
            header.iter().position(|column| {
                names
                    .iter()
                    .any(|name| column.trim().eq_ignore_ascii_case(name))
            })
        };
        Some(Self {
            width: header.len(),
            url: find(&["url", "login_uri", "website", "origin"])?,
            username: find(&["username", "login_username", "user name", "login"]),
            password: find(&["password", "login_password"])?,
            kind: find(&["type"]).filter(|_| find(&["login_uri"]).is_some()),
        })
    }
}

/// The site a file names: a full address, or a bare host, taken as HTTPS.
/// Bitwarden joins several with commas, and the first usable one is taken.
fn site_of(raw: &str) -> Result<NormalizedOrigin, AutofillError> {
    let read = |raw: &str| {
        let raw = raw.trim();
        if raw.contains("://") || raw.is_empty() {
            NormalizedOrigin::from_url(raw)
        } else {
            NormalizedOrigin::from_url(&format!("https://{raw}"))
        }
    };
    let whole = read(raw);
    if whole.is_ok() || !raw.contains(',') {
        return whole;
    }
    raw.split(',')
        .map(read)
        .find(Result::is_ok)
        .unwrap_or(whole)
}

/// Reads the file a browser or password manager exported.
pub fn parse(bytes: &[u8]) -> Result<PasswordCsv, PasswordCsvError> {
    if bytes.len() as u64 > MAX_PASSWORD_CSV_BYTES {
        return Err(PasswordCsvError::TooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| PasswordCsvError::NotText)?;
    let mut rows = Rows {
        rest: text.strip_prefix('\u{feff}').unwrap_or(text),
    };
    let columns = rows
        .next()
        .flatten()
        .as_ref()
        .and_then(Columns::of)
        .ok_or(PasswordCsvError::UnknownFormat)?;
    let mut read = PasswordCsv {
        logins: Vec::new(),
        skipped: SkippedRows::default(),
    };
    for (count, row) in rows.enumerate() {
        if count == MAX_ROWS {
            return Err(PasswordCsvError::TooLarge);
        }
        let Some(row) = row.filter(|row| row.len() == columns.width) else {
            read.skipped.invalid += 1;
            continue;
        };
        let field = |at: usize| row.get(at).map_or("", |field| field.as_str());
        if columns
            .kind
            .is_some_and(|kind| !field(kind).trim().eq_ignore_ascii_case("login"))
        {
            read.skipped.other_kinds += 1;
            continue;
        }
        let origin = match site_of(field(columns.url)) {
            Ok(origin) => origin,
            Err(AutofillError::InsecureOrigin) => {
                read.skipped.insecure += 1;
                continue;
            }
            Err(_) => {
                read.skipped.invalid += 1;
                continue;
            }
        };
        let (Ok(username), Ok(password)) = (
            validate_username(columns.username.map_or("", field)),
            validate_password(field(columns.password)),
        ) else {
            read.skipped.invalid += 1;
            continue;
        };
        read.logins.push(ImportedLogin {
            origin,
            username,
            password,
        });
    }
    Ok(read)
}

/// What importing a file would do to a vault.
pub struct ImportPlan {
    /// Logins to write: those new to the vault, and those whose password the
    /// file changes. One of each site and username.
    pub writes: Vec<ImportedLogin>,
    pub new: u32,
    pub updated: u32,
    /// Already saved just so, or named again further down the file.
    pub duplicates: u32,
}

/// Settles a file against the vault. `saved` answers the password the vault
/// holds for a site and username. Of a login named twice the last one counts.
pub fn plan(
    logins: Vec<ImportedLogin>,
    mut saved: impl FnMut(&NormalizedOrigin, &str) -> Option<Zeroizing<String>>,
) -> ImportPlan {
    let mut last: HashMap<(String, String), usize> = HashMap::new();
    for (at, login) in logins.iter().enumerate() {
        last.insert(
            (login.origin.as_str().to_owned(), login.username.clone()),
            at,
        );
    }
    let mut plan = ImportPlan {
        writes: Vec::with_capacity(last.len()),
        new: 0,
        updated: 0,
        duplicates: 0,
    };
    for (at, login) in logins.into_iter().enumerate() {
        let key = (login.origin.as_str().to_owned(), login.username.clone());
        if last.get(&key) != Some(&at) {
            plan.duplicates += 1;
            continue;
        }
        match saved(&login.origin, &login.username) {
            Some(password) if password.as_str() == login.password.as_str() => {
                plan.duplicates += 1;
                continue;
            }
            Some(_) => plan.updated += 1,
            None => plan.new += 1,
        }
        plan.writes.push(login);
    }
    plan
}

fn write_field(value: &str, out: &mut String) {
    let bare = !value.contains(['"', ',', '\r', '\n'])
        && !value.starts_with([' ', '\t'])
        && !value.ends_with([' ', '\t']);
    if bare {
        out.push_str(value);
        return;
    }
    out.push('"');
    for (at, part) in value.split('"').enumerate() {
        if at > 0 {
            out.push_str("\"\"");
        }
        out.push_str(part);
    }
    out.push('"');
}

/// Adds one login to an export, after [`EXPORT_HEADER`]. A value is written as
/// it is, even one a spreadsheet would read as a formula: changing it would
/// change the password.
pub fn write_login(origin: &NormalizedOrigin, username: &str, password: &str, out: &mut String) {
    write_field(&origin.host(), out);
    out.push(',');
    write_field(origin.as_str(), out);
    out.push(',');
    write_field(username, out);
    out.push(',');
    write_field(password, out);
    out.push_str(",\r\n");
}

/// Room one login takes at most, so an export's buffer never moves and leaves
/// an unwiped copy behind.
pub fn login_bytes(origin: &NormalizedOrigin, username: &str, password: &str) -> usize {
    2 * (2 * origin.as_str().len() + username.len() + password.len()) + 16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Vec<(String, String, String)> {
        parse(text.as_bytes())
            .map(|read| {
                read.logins
                    .iter()
                    .map(|login| {
                        (
                            login.origin.as_str().to_owned(),
                            login.username.clone(),
                            login.password.as_str().to_owned(),
                        )
                    })
                    .collect()
            })
            .unwrap()
    }

    fn login(origin: &str, username: &str, password: &str) -> (String, String, String) {
        (origin.into(), username.into(), password.into())
    }

    #[test]
    fn reads_the_files_of_every_supported_browser() {
        let chrome =
            "name,url,username,password,note\nGitHub,https://github.com/login,alice,pw1,\n";
        assert_eq!(read(chrome), [login("https://github.com", "alice", "pw1")]);
        let firefox = "\"url\",\"username\",\"password\",\"httpRealm\",\"formActionOrigin\",\"guid\",\"timeCreated\",\"timeLastUsed\",\"timePasswordChanged\"\r\n\"https://zen.example\",\"bob\",\"pw2\",,\"https://zen.example\",\"{1}\",\"1\",\"2\",\"3\"\r\n";
        assert_eq!(read(firefox), [login("https://zen.example", "bob", "pw2")]);
        let bitwarden = "folder,favorite,type,name,notes,fields,reprompt,login_uri,login_username,login_password,login_totp\n,,login,Shop,,,0,shop.example,eve,pw3,\n,1,note,Secret,\"a\nb\",,0,,,,\n,,card,Visa,,,0,,,,\n,,login,Two,,,0,\"androidapp://x,https://two.example/a\",kim,pw4,\n";
        assert_eq!(
            read(bitwarden),
            [
                login("https://shop.example", "eve", "pw3"),
                login("https://two.example", "kim", "pw4"),
            ]
        );
        assert_eq!(parse(bitwarden.as_bytes()).unwrap().skipped.other_kinds, 2);
    }

    #[test]
    fn quoted_commas_quotes_line_breaks_and_a_byte_order_mark_are_read_whole() {
        let text = "\u{feff}name,url,username,password,note\r\n\"A, B\",https://a.example,\"a \"\"x\"\"\",\"p,\"\"w\"\"\r\nend \",\"line\r\nline\"\r\n\r\n";
        assert_eq!(
            read(text),
            [login("https://a.example", "a \"x\"", "p,\"w\"\r\nend ")]
        );
    }

    #[test]
    fn rows_that_cannot_be_saved_are_counted_and_the_rest_still_read() {
        let text = "url,username,password\nhttp://plain.example,a,pw\n,a,pw\nhttps://no-password.example,a,\nhttps://short.example,a\nhttps://long.example,a,pw,extra\nandroid://hash@com.app/,a,pw\nhttps://bad.example,\"a\"b,pw\nhttps://open.example,a,\"pw\nhttps://good.example,a,pw\n";
        let read = parse(text.as_bytes()).unwrap();
        assert_eq!(read.logins.len(), 1);
        assert_eq!(read.logins[0].origin.as_str(), "https://good.example");
        assert_eq!(
            read.skipped,
            SkippedRows {
                other_kinds: 0,
                insecure: 1,
                invalid: 7
            }
        );
    }

    #[test]
    fn a_file_that_is_no_password_export_is_refused_whole() {
        let refused = |bytes: &[u8]| parse(bytes).err().unwrap();
        for text in [
            "",
            "\n\n",
            "date,title,url\n",
            "\"url,password\n",
            "a,b\n1,2\n",
        ] {
            assert_eq!(refused(text.as_bytes()), PasswordCsvError::UnknownFormat);
        }
        assert_eq!(
            refused(b"url,password\n\xff\xfe,1"),
            PasswordCsvError::NotText
        );
        let large = vec![b'a'; MAX_PASSWORD_CSV_BYTES as usize + 1];
        assert_eq!(refused(&large), PasswordCsvError::TooLarge);
        let long = format!(
            "url,password\n{}",
            "https://a.example,p\n".repeat(MAX_ROWS + 1)
        );
        assert_eq!(refused(long.as_bytes()), PasswordCsvError::TooLarge);
    }

    #[test]
    fn the_vault_keeps_what_it_has_and_takes_what_changed() {
        let text = "url,username,password\nhttps://a.example,same,1\nhttps://a.example,changed,2\nhttps://a.example,new,3\nhttps://b.example,twice,old\nhttps://b.example,twice,last\n";
        let plan = plan(
            parse(text.as_bytes()).unwrap().logins,
            |_, username| match username {
                "same" | "changed" => Some(Zeroizing::new("1".to_owned())),
                _ => None,
            },
        );
        assert_eq!((plan.new, plan.updated, plan.duplicates), (2, 1, 2));
        let written: Vec<_> = plan
            .writes
            .iter()
            .map(|login| (login.username.as_str(), login.password.as_str()))
            .collect();
        assert_eq!(written, [("changed", "2"), ("new", "3"), ("twice", "last")]);
    }

    #[test]
    fn an_export_reads_back_as_it_was() {
        let hard = [
            ("https://a.example", "plain", "pw"),
            ("https://b.example:8443", "a,b\"c", "=1+1,\"\"\r\n x "),
            ("http://localhost:3000", "", " lead"),
        ];
        let mut out = String::from(EXPORT_HEADER);
        for (origin, username, password) in hard {
            let origin = NormalizedOrigin::from_url(origin).unwrap();
            let before = out.len();
            write_login(&origin, username, password, &mut out);
            assert!(out.len() - before <= login_bytes(&origin, username, password));
        }
        assert_eq!(read(&out), hard.map(|(o, u, p)| login(o, u, p)));
    }

    proptest::proptest! {
        #[test]
        fn no_file_panics(bytes in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..400)) {
            let mut text = b"url,username,password\n".to_vec();
            text.extend(bytes);
            let _ = parse(&text);
        }

        #[test]
        fn any_password_survives_the_round_trip(password in "[^\0]{1,60}", username in "[a-z,\"]{0,12}") {
            let origin = NormalizedOrigin::from_url("https://a.example").unwrap();
            let mut out = String::from(EXPORT_HEADER);
            write_login(&origin, &username, &password, &mut out);
            assert!(out.len() <= EXPORT_HEADER.len() + login_bytes(&origin, &username, &password));
            assert_eq!(read(&out), [login("https://a.example", &username, &password)]);
        }
    }
}
