//! The same one-entry change for Codex, whose settings are TOML.
//!
//! `toml_edit` keeps comments and layout but writes every line ending as LF,
//! so it works on a copy and only the lines it changed go into the file.

use std::ops::Range;

use serde_json::{Map, Value as Plain};
use toml_edit::{value, Array, Document, DocumentMut, Item, Table, TableLike, Value};

use super::json::line_ending;
use super::{Entry, Unfit};

const MARK: &str = "\u{feff}";
/// What only a server reached by address may have. Codex refuses its whole
/// configuration when one of these stands beside `command`.
const BY_ADDRESS: [&str; 5] = [
    "url",
    "bearer_token",
    "bearer_token_env_var",
    "http_headers",
    "env_http_headers",
];

/// What stands at `[parent.name]`.
pub(super) enum Found {
    Nothing,
    /// An entry that starts no program, or not in a way we would write.
    Other,
    Program(Entry),
}

pub(super) fn get(text: &str, parent: &str, name: &str) -> Result<Found, Unfit> {
    let (_, document) = read(text)?;
    let Some(servers) = document.get(parent) else {
        return Ok(Found::Nothing);
    };
    let servers = servers.as_table_like().ok_or(Unfit)?;
    let Some(entry) = servers.get(name) else {
        return Ok(Found::Nothing);
    };
    Ok(entry
        .as_table_like()
        .and_then(program)
        .map_or(Found::Other, Found::Program))
}

fn program(entry: &dyn TableLike) -> Option<Entry> {
    Some(Entry {
        command: entry.get("command")?.as_str()?.to_owned(),
        args: match entry.get("args") {
            None => Vec::new(),
            Some(args) => args
                .as_array()?
                .iter()
                .map(|arg| arg.as_str().map(str::to_owned))
                .collect::<Option<_>>()?,
        },
    })
}

/// Sets the program of `[parent.name]`. Other options of the entry stay.
pub(super) fn set(text: &str, parent: &str, name: &str, entry: &Entry) -> Result<String, Unfit> {
    let (source, mut document) = read(text)?;
    if !document.contains_key(parent) {
        let mut servers = Table::new();
        servers.set_implicit(true);
        document.insert(parent, Item::Table(servers));
    }
    let servers = document
        .get_mut(parent)
        .and_then(Item::as_table_like_mut)
        .ok_or(Unfit)?;
    if servers
        .get(name)
        .is_none_or(|item| item.as_table_like().is_none())
    {
        servers.insert(name, Item::Table(Table::new()));
    }
    let table = servers
        .get_mut(name)
        .and_then(Item::as_table_like_mut)
        .ok_or(Unfit)?;
    for key in BY_ADDRESS {
        table.remove(key);
    }
    put(table, "command", Value::from(entry.command.as_str()));
    put(
        table,
        "args",
        Value::Array(entry.args.iter().map(String::as_str).collect::<Array>()),
    );
    let changed = merged(text, &source, &document.to_string());
    match get(&changed, parent, name)? {
        Found::Program(written) if written == *entry => {}
        _ => return Err(Unfit),
    }
    only_differs_at(text, &changed, parent, name)?;
    Ok(changed)
}

/// The text without `[parent.name]` and its own tables. `None` when there is
/// none.
pub(super) fn remove(text: &str, parent: &str, name: &str) -> Result<Option<String>, Unfit> {
    let (source, mut document) = read(text)?;
    let Some(servers) = document.get_mut(parent) else {
        return Ok(None);
    };
    let servers = servers.as_table_like_mut().ok_or(Unfit)?;
    if servers.remove(name).is_none() {
        return Ok(None);
    }
    let changed = match own_lines(&source, parent, name) {
        Some(lines) => without_lines(text, &source, &lines),
        // Between the braces of another table.
        None => merged(text, &source, &document.to_string()),
    };
    if !matches!(get(&changed, parent, name)?, Found::Nothing) {
        return Err(Unfit);
    }
    only_differs_at(text, &changed, parent, name)?;
    Ok(Some(changed))
}

/// The lines `[parent.name]` and its own tables stand on. `toml_edit` would
/// take the remarks above them out as well, and those are the person's: often
/// another server, switched off for now. `None` when it shares its lines.
fn own_lines(source: &str, parent: &str, name: &str) -> Option<Vec<Range<usize>>> {
    let document = Document::parse(source).ok()?;
    let mut places = Vec::new();
    places_of(document.get(parent)?.as_table()?, name, &mut places)?;
    let line = |at: usize| Some(source.get(..at)?.matches('\n').count());
    places
        .into_iter()
        .map(|place| Some(line(place.start)?..line(place.end)? + 1))
        .collect()
}

/// Each table from its header to its last value, and each value by itself.
fn places_of(table: &Table, name: &str, places: &mut Vec<Range<usize>>) -> Option<()> {
    let own = |inner: &Table, places: &mut Vec<Range<usize>>| {
        let header = (!inner.is_dotted() && !inner.is_implicit())
            .then(|| inner.span())
            .flatten();
        let mut values = Vec::new();
        for (name, item) in inner {
            let below = item.as_table().is_some_and(|table| !table.is_dotted());
            let into = if below || item.is_array_of_tables() {
                &mut *places
            } else {
                &mut values
            };
            places_of(inner, name, into)?;
        }
        match header {
            Some(header) => {
                let end = values.iter().map(|value| value.end).max();
                places.push(header.start..end.unwrap_or(header.end));
            }
            None => places.append(&mut values),
        }
        Some(())
    };
    match table.get(name)? {
        Item::None => None,
        Item::Value(value) => {
            places.push(table.key(name)?.span()?.start..value.span()?.end);
            Some(())
        }
        Item::Table(inner) => own(inner, places),
        Item::ArrayOfTables(tables) => tables.iter().try_for_each(|inner| own(inner, places)),
    }
}

/// `text` without those lines, and without the blank ones above a table.
fn without_lines(text: &str, source: &str, lines: &[Range<usize>]) -> String {
    let mark = if text.starts_with(MARK) { MARK } else { "" };
    let body: Vec<_> = text[mark.len()..].split_inclusive('\n').collect();
    let mut kept = vec![true; body.len()];
    for lines in lines {
        let blank = |line: &usize| body.get(*line).is_some_and(|line| line.trim().is_empty());
        let table = source
            .lines()
            .nth(lines.start)
            .is_some_and(|line| line.trim_start().starts_with('['));
        let above = (0..lines.start)
            .rev()
            .take_while(|line| table && blank(line));
        for line in lines.clone().chain(above) {
            if let Some(kept) = kept.get_mut(line) {
                *kept = false;
            }
        }
    }
    let kept = body.iter().zip(kept).filter(|(_, kept)| *kept);
    let mut result: String = std::iter::once(mark)
        .chain(kept.map(|(line, _)| *line))
        .collect();
    // A file that did not end its last line still does not.
    if !text.ends_with('\n') {
        if let Some(line) = result.strip_suffix('\n') {
            result.truncate(line.strip_suffix('\r').unwrap_or(line).len());
        }
    }
    result
}

/// Keeps a remark behind the value it replaces.
fn put(table: &mut dyn TableLike, key: &str, mut new: Value) {
    match table.get_mut(key) {
        Some(item) => {
            if let Some(old) = item.as_value() {
                *new.decor_mut() = old.decor().clone();
            }
            *item = Item::Value(new);
        }
        None => {
            table.insert(key, value(new));
        }
    }
}

/// The text as `toml_edit` writes it: LF, no mark, a line end at the end.
fn read(text: &str) -> Result<(String, DocumentMut), Unfit> {
    let mut source = text
        .strip_prefix(MARK)
        .unwrap_or(text)
        .replace("\r\n", "\n");
    if !source.is_empty() && !source.ends_with('\n') {
        source.push('\n');
    }
    let document: DocumentMut = source.parse().map_err(|_| Unfit)?;
    // Should it ever write back something else, the file is not ours to touch.
    if document.to_string() != source {
        return Err(Unfit);
    }
    Ok((source, document))
}

/// The lines of `text`, but for those that `changed` has other than `source`.
fn merged(text: &str, source: &str, changed: &str) -> String {
    let mark = if text.starts_with(MARK) { MARK } else { "" };
    let body = &text[mark.len()..];
    let line = line_ending(text);
    let ended = body.is_empty() || body.ends_with('\n');
    let original: Vec<_> = body.split_inclusive('\n').collect();
    let old: Vec<_> = source.split_inclusive('\n').collect();
    let new: Vec<_> = changed.split_inclusive('\n').collect();
    let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let most = old.len().min(new.len()) - head;
    let tail = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(most)
        .take_while(|(a, b)| a == b)
        .count();
    let kept = original
        .iter()
        .take(head)
        .chain(original.iter().skip(old.len() - tail));
    let mut result = String::with_capacity(text.len() + 256);
    result.push_str(mark);
    for (index, piece) in kept.enumerate() {
        if index == head {
            push_lines(&mut result, &new[head..new.len() - tail], line);
        }
        result.push_str(piece);
        if !piece.ends_with('\n') {
            result.push_str(line);
        }
    }
    if tail == 0 {
        push_lines(&mut result, &new[head..], line);
    }
    // A file that did not end its last line still does not.
    if !ended && result.ends_with(line) {
        result.truncate(result.len() - line.len());
    }
    result
}

fn push_lines(result: &mut String, lines: &[&str], line: &str) {
    for piece in lines {
        result.push_str(piece.strip_suffix('\n').unwrap_or(piece));
        result.push_str(line);
    }
}

/// Read again, the new text is the old one but for the one entry.
fn only_differs_at(before: &str, after: &str, parent: &str, name: &str) -> Result<(), Unfit> {
    let without = |text: &str| {
        let (_, document) = read(text)?;
        let mut root = plain_table(document.as_table());
        if let Some(Plain::Object(servers)) = root.get_mut(parent) {
            servers.remove(name);
            if servers.is_empty() {
                root.remove(parent);
            }
        }
        Ok::<_, Unfit>(root)
    };
    if without(before)? == without(after)? {
        Ok(())
    } else {
        Err(Unfit)
    }
}

fn plain_table(table: &dyn TableLike) -> Map<String, Plain> {
    table
        .iter()
        .map(|(key, item)| (key.to_owned(), plain_item(item)))
        .collect()
}

fn plain_item(item: &Item) -> Plain {
    match item {
        Item::None => Plain::Null,
        Item::Value(value) => plain_value(value),
        Item::Table(table) => Plain::Object(plain_table(table)),
        Item::ArrayOfTables(tables) => tables
            .iter()
            .map(|table| Plain::Object(plain_table(table)))
            .collect(),
    }
}

fn plain_value(value: &Value) -> Plain {
    match value {
        Value::String(text) => Plain::String(text.value().clone()),
        Value::Array(items) => items.iter().map(plain_value).collect(),
        Value::InlineTable(table) => Plain::Object(plain_table(table)),
        // As written, and not to be taken for a string.
        Value::Integer(_) | Value::Float(_) | Value::Boolean(_) | Value::Datetime(_) => {
            let mut bare = value.clone();
            bare.decor_mut().clear();
            Plain::Array(vec![Plain::Null, Plain::String(bare.to_string())])
        }
    }
}
