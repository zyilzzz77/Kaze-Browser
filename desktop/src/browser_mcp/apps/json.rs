//! Changes one entry of another app's JSON settings and no byte around it.
//!
//! The text is never written back through a parsed value: that would lose the
//! person's comments, order and layout. Comments, trailing commas and a byte
//! order mark are read, as the apps themselves read them. A change is parsed
//! again before anybody writes it, and refused if anything else differs.

use std::ops::Range;

use serde::de::IgnoredAny;
use serde_json::{Map, Value};

use super::Unfit;

const MAX_DEPTH: usize = 64;
const MARK: &str = "\u{feff}";

/// A value to write, with its members in the order an app's guide shows them.
#[derive(Clone, Debug)]
pub(super) enum Json {
    Text(String),
    Flag(bool),
    List(Vec<String>),
    Object(Vec<(&'static str, Json)>),
}

impl Json {
    fn value(&self) -> Value {
        match self {
            Self::Text(text) => Value::String(text.clone()),
            Self::Flag(flag) => Value::Bool(*flag),
            Self::List(items) => Value::Array(items.iter().cloned().map(Value::String).collect()),
            Self::Object(members) => Value::Object(
                members
                    .iter()
                    .map(|(name, member)| ((*name).to_owned(), member.value()))
                    .collect(),
            ),
        }
    }

    /// On one line without an indent, else one member to a line below it.
    fn write(&self, indent: Option<&str>, style: &Style) -> String {
        let gap = style.gap;
        match self {
            Self::Text(text) => quoted(text),
            Self::Flag(flag) => flag.to_string(),
            Self::List(items) => {
                let items: Vec<_> = items.iter().map(|item| quoted(item)).collect();
                format!("[{}]", items.join(&format!(",{gap}")))
            }
            Self::Object(members) => {
                let inner = indent.map(|indent| format!("{indent}{}", style.unit));
                let members: Vec<_> = members
                    .iter()
                    .map(|(name, member)| {
                        let value = member.write(inner.as_deref(), style);
                        format!("{}:{gap}{value}", quoted(name))
                    })
                    .collect();
                match (indent, inner) {
                    (Some(indent), Some(inner)) => {
                        let line = style.line;
                        let members = members.join(&format!(",{line}{inner}"));
                        format!("{{{line}{inner}{members}{line}{indent}}}")
                    }
                    _ => format!("{{{}}}", members.join(&format!(",{gap}"))),
                }
            }
        }
    }
}

fn quoted(text: &str) -> String {
    Value::from(text).to_string()
}

/// How the file is laid out, to write the entry like its neighbours.
struct Style {
    line: &'static str,
    unit: String,
    gap: &'static str,
    one_line: bool,
}

impl Style {
    fn of(text: &str, root: Option<&Object>) -> Self {
        let last = root.and_then(|root| root.last.as_ref());
        Self {
            line: line_ending(text),
            unit: last
                .and_then(|member| own_line(text, member.key.start))
                .filter(|indent| !indent.is_empty())
                .unwrap_or("  ")
                .to_owned(),
            gap: if last.is_some_and(|member| !member.spaced) {
                ""
            } else {
                " "
            },
            one_line: last.is_some() && !text.contains('\n'),
        }
    }
}

pub(super) fn line_ending(text: &str) -> &'static str {
    match text.find('\n') {
        Some(at) if text[..at].ends_with('\r') => "\r\n",
        _ => "\n",
    }
}

#[derive(Clone)]
struct Member {
    key: Range<usize>,
    value: Range<usize>,
    /// A blank stands between the colon and the value.
    spaced: bool,
}

/// One object of the text and where `wanted` stands among its members. Only
/// what a change needs is kept: `.claude.json` may hold a great many members.
struct Object {
    open: usize,
    close: usize,
    before: Option<Member>,
    wanted: Option<Member>,
    last: Option<Member>,
    members: usize,
}

/// The entry at `path`, when there is one.
pub(super) fn get(text: &str, path: &[&str]) -> Result<Option<Value>, Unfit> {
    if is_empty(text) {
        return Ok(None);
    }
    let plain = plain(text)?;
    let levels = walk(&plain, path)?;
    if levels.len() != path.len() {
        return Ok(None);
    }
    levels
        .last()
        .and_then(|level| level.wanted.as_ref())
        .map(|member| parsed(plain.get(member.value.clone()).ok_or(Unfit)?))
        .transpose()
}

/// The text with `value` at `path`, making the objects above it as needed.
pub(super) fn set(text: &str, path: &[&str], value: &Json) -> Result<String, Unfit> {
    let started;
    let text = if is_empty(text) {
        let mark = if text.starts_with(MARK) { MARK } else { "" };
        started = format!("{mark}{{}}\n");
        started.as_str()
    } else {
        text
    };
    let plain = plain(text)?;
    let levels = walk(&plain, path)?;
    let style = Style::of(text, levels.first());
    let object = levels.last().ok_or(Unfit)?;
    let changed = match &object.wanted {
        Some(member) => {
            let indent = own_line(text, member.key.start);
            let written = value.write(indent, &style);
            spliced(text, vec![(member.value.clone(), written)])?
        }
        None => {
            let missing = path.get(levels.len() - 1..).ok_or(Unfit)?;
            spliced(text, inserted(text, object, missing, value, &style)?)?
        }
    };
    only_differs_at(text, &changed, path, Some(value))?;
    Ok(changed)
}

/// The text without the entry at `path`. `None` when there is none.
pub(super) fn remove(text: &str, path: &[&str]) -> Result<Option<String>, Unfit> {
    if is_empty(text) {
        return Ok(None);
    }
    let plain = plain(text)?;
    let levels = walk(&plain, path)?;
    if levels.len() != path.len() {
        return Ok(None);
    }
    let Some((object, member)) = levels
        .last()
        .and_then(|object| Some((object, object.wanted.as_ref()?)))
    else {
        return Ok(None);
    };
    let bytes = text.as_bytes();
    let mut cuts = Vec::new();
    let mut end = member.value.end;
    let next = trivia(bytes, end);
    // One comma goes with the entry: its own, or the one before when it is
    // the last. On a line of its own a last entry has one of its own if the
    // file ends its lists that way.
    let last = object.last.as_ref().map(|last| last.key.start) == Some(member.key.start);
    let shares_line = own_line(text, member.key.start).is_none();
    let inline_last = last && shares_line && object.before.is_some();
    if bytes.get(next) == Some(&b',') && !inline_last {
        cuts.push((next..next + 1, String::new()));
        end = next + 1;
    } else if let Some(before) = &object.before {
        let comma = trivia(bytes, before.value.end);
        if bytes.get(comma) != Some(&b',') {
            return Err(Unfit);
        }
        cuts.push((comma..comma + 1, String::new()));
    }
    let start = lead(bytes, member.key.start, member.value.end..end);
    let left: String = [
        text.get(object.open + 1..start),
        text.get(member.value.end..object.close),
    ]
    .into_iter()
    .flatten()
    .collect();
    if object.members == 1 && left.trim_matches([' ', '\t', '\r', '\n', ',']).is_empty() {
        cuts = vec![(object.open + 1..object.close, String::new())];
    } else {
        cuts.push((start..member.value.end, String::new()));
    }
    let changed = spliced(text, cuts)?;
    only_differs_at(text, &changed, path, None)?;
    Ok(Some(changed))
}

/// Where the member's own space begins: with its line, when it can go whole.
/// `rest` is what is between its value and its end, and may be a remark.
fn lead(bytes: &[u8], key: usize, rest: Range<usize>) -> usize {
    let blank = |byte: Option<&u8>| matches!(byte, Some(b' ' | b'\t'));
    let mut start = key;
    while start > 0 && blank(bytes.get(start - 1)) {
        start -= 1;
    }
    let ends_line = matches!(bytes.get(line_end(bytes, rest.end)), Some(b'\n' | b'\r'))
        && !bytes.get(rest).unwrap_or_default().contains(&b'\n');
    let above = bytes.get(..start.saturating_sub(1)).unwrap_or_default();
    let above = above.rsplit(|byte| *byte == b'\n').next();
    // What is left would become part of a remark on the line above.
    let remark = above.is_some_and(|line| line.windows(2).any(|pair| pair == b"//"));
    if start > 0 && bytes.get(start - 1) == Some(&b'\n') && (ends_line || !remark) {
        start -= 1;
        if start > 0 && bytes.get(start - 1) == Some(&b'\r') {
            start -= 1;
        }
    }
    start
}

/// The pieces that put a new member behind the last one of `object`. The
/// first of `missing` is its name; the others are objects it has to hold.
fn inserted(
    text: &str,
    object: &Object,
    missing: &[&str],
    value: &Json,
    style: &Style,
) -> Result<Vec<(Range<usize>, String)>, Unfit> {
    let bytes = text.as_bytes();
    let member = |indent: Option<&str>| nested(missing, value, indent, style);
    let Some(last) = &object.last else {
        let interior = object.open + 1..object.close;
        if style.one_line {
            return Ok(vec![(interior.start..interior.start, member(None)?)]);
        }
        let outer = line_indent(text, object.open);
        let indent = format!("{outer}{}", style.unit);
        let line = style.line;
        let written = member(Some(&indent))?;
        let blank = text.get(interior.clone()).ok_or(Unfit)?.trim().is_empty();
        return Ok(vec![if blank {
            (interior, format!("{line}{indent}{written}{line}{outer}"))
        } else {
            let spot = line_end(bytes, interior.start);
            (spot..spot, format!("{line}{indent}{written}"))
        }]);
    };
    let end = last.value.end;
    let next = trivia(bytes, end);
    let trailing = bytes.get(next) == Some(&b',');
    let Some(indent) = own_line(text, last.key.start) else {
        // Before a trailing comma, which then follows the new member.
        let written = format!(",{}{}", style.gap, member(None)?);
        return Ok(vec![(end..end, written)]);
    };
    // Behind a remark on the last member's line, so that it stays there.
    let spot = line_end(bytes, if trailing { next + 1 } else { end });
    let comma = |wanted: bool| if wanted { "," } else { "" };
    Ok(vec![
        (end..end, comma(!trailing).to_owned()),
        (
            spot..spot,
            format!(
                "{}{indent}{}{}",
                style.line,
                member(Some(indent))?,
                comma(trailing)
            ),
        ),
    ])
}

/// `"name": value` for the first name, each further one an object inside.
fn nested(
    names: &[&str],
    value: &Json,
    indent: Option<&str>,
    style: &Style,
) -> Result<String, Unfit> {
    let (name, inside) = names.split_first().ok_or(Unfit)?;
    let written = if inside.is_empty() {
        value.write(indent, style)
    } else {
        let inner = indent.map(|indent| format!("{indent}{}", style.unit));
        let member = nested(inside, value, inner.as_deref(), style)?;
        match (indent, inner) {
            (Some(indent), Some(inner)) => {
                let line = style.line;
                format!("{{{line}{inner}{member}{line}{indent}}}")
            }
            _ => format!("{{{member}}}"),
        }
    };
    Ok(format!("{}:{}{written}", quoted(name), style.gap))
}

fn spliced(text: &str, mut pieces: Vec<(Range<usize>, String)>) -> Result<String, Unfit> {
    // Stable: of two pieces for one place the first given comes first.
    pieces.sort_by_key(|(range, _)| range.start);
    let mut changed = String::with_capacity(text.len() + 512);
    let mut at = 0;
    for (range, piece) in pieces {
        changed.push_str(text.get(at..range.start).ok_or(Unfit)?);
        changed.push_str(&piece);
        at = range.end;
    }
    changed.push_str(text.get(at..).ok_or(Unfit)?);
    Ok(changed)
}

/// The last word on a change: read as the app will read it, it is the old
/// file but for the one entry.
fn only_differs_at(
    before: &str,
    after: &str,
    path: &[&str],
    entry: Option<&Json>,
) -> Result<(), Unfit> {
    let mut before = parsed(&plain(before)?)?;
    let mut after = parsed(&plain(after)?)?;
    if taken(&mut after, path, false)? != entry.map(Json::value) {
        return Err(Unfit);
    }
    // Objects made on the way to the entry are part of the change.
    taken(&mut before, path, entry.is_some())?;
    if before == after {
        Ok(())
    } else {
        Err(Unfit)
    }
}

fn taken(root: &mut Value, path: &[&str], make: bool) -> Result<Option<Value>, Unfit> {
    let (name, parents) = path.split_last().ok_or(Unfit)?;
    let mut object = root.as_object_mut().ok_or(Unfit)?;
    for parent in parents {
        if make && !object.contains_key(*parent) {
            object.insert((*parent).to_owned(), Value::Object(Map::new()));
        }
        let Some(inner) = object.get_mut(*parent) else {
            return Ok(None);
        };
        object = inner.as_object_mut().ok_or(Unfit)?;
    }
    Ok(object.remove(*name))
}

fn parsed(plain: &str) -> Result<Value, Unfit> {
    serde_json::from_str(plain).map_err(|_| Unfit)
}

fn is_empty(text: &str) -> bool {
    text.strip_prefix(MARK).unwrap_or(text).trim().is_empty()
}

/// Strict JSON of the same length: what only a lenient reader takes is blanked
/// out, so every place in it is the same place in the text.
fn plain(text: &str) -> Result<String, Unfit> {
    let mut bytes = text.as_bytes().to_vec();
    if text.starts_with(MARK) {
        blank(&mut bytes, 0..MARK.len());
    }
    let mut at = 0;
    let mut depth = 0_usize;
    let mut previous = b'{';
    // A comma that has a value before it, while nothing has followed it.
    let mut trailing = None;
    while let Some(&byte) = bytes.get(at) {
        let mut end = at + 1;
        match byte {
            b' ' | b'\t' | b'\r' | b'\n' => {
                at = end;
                continue;
            }
            b'/' => {
                end = comment_end(&bytes, at).ok_or(Unfit)?;
                blank(&mut bytes, at..end);
                at = end;
                continue;
            }
            b'"' => end = string_end(&bytes, at).ok_or(Unfit)?,
            b'{' | b'[' => {
                depth += 1;
                if depth > MAX_DEPTH {
                    return Err(Unfit);
                }
            }
            b'}' | b']' => {
                depth = depth.checked_sub(1).ok_or(Unfit)?;
                if let Some(comma) = trailing {
                    blank(&mut bytes, comma..comma + 1);
                }
            }
            _ => {}
        }
        trailing = (byte == b',' && !matches!(previous, b'{' | b'[' | b',' | b':')).then_some(at);
        previous = byte;
        at = end;
    }
    let plain = String::from_utf8(bytes).map_err(|_| Unfit)?;
    serde_json::from_str::<IgnoredAny>(&plain).map_err(|_| Unfit)?;
    Ok(plain)
}

fn blank(bytes: &mut [u8], range: Range<usize>) {
    for byte in bytes.get_mut(range).into_iter().flatten() {
        if !matches!(byte, b'\r' | b'\n') {
            *byte = b' ';
        }
    }
}

/// Past the comment at `at`. A line comment ends before its line does.
fn comment_end(bytes: &[u8], at: usize) -> Option<usize> {
    let inside = bytes.get(at + 2..)?;
    match bytes.get(at + 1)? {
        b'/' => Some(
            inside
                .iter()
                .position(|byte| matches!(byte, b'\r' | b'\n'))
                .map_or(bytes.len(), |end| at + 2 + end),
        ),
        b'*' => inside
            .windows(2)
            .position(|pair| pair == b"*/")
            .map(|end| at + 2 + end + 2),
        _ => None,
    }
}

fn string_end(bytes: &[u8], at: usize) -> Option<usize> {
    let mut at = at + 1;
    loop {
        match bytes.get(at)? {
            b'"' => return Some(at + 1),
            b'\\' => at += 2,
            _ => at += 1,
        }
    }
}

fn space(bytes: &[u8], mut at: usize) -> usize {
    while matches!(bytes.get(at), Some(b' ' | b'\t' | b'\r' | b'\n')) {
        at += 1;
    }
    at
}

/// Past the space and the comments at `at`.
fn trivia(bytes: &[u8], at: usize) -> usize {
    let mut at = space(bytes, at);
    while bytes.get(at) == Some(&b'/') {
        let Some(end) = comment_end(bytes, at) else {
            return at;
        };
        at = space(bytes, end);
    }
    at
}

/// The end of the line when only space and comments are left on it, else `at`.
fn line_end(bytes: &[u8], at: usize) -> usize {
    let mut end = at;
    loop {
        match bytes.get(end) {
            Some(b' ' | b'\t') => end += 1,
            Some(b'/') => match comment_end(bytes, end) {
                Some(past) if !bytes.get(end..past).unwrap_or(&[]).contains(&b'\n') => end = past,
                _ => return at,
            },
            Some(b'\r' | b'\n') => return end,
            _ => return at,
        }
    }
}

/// The indent of `at` when it is the first thing on its line.
fn own_line(text: &str, at: usize) -> Option<&str> {
    let before = text.get(..at)?;
    let start = before.trim_end_matches([' ', '\t']).len();
    before
        .get(..start)?
        .ends_with('\n')
        .then(|| &before[start..])
}

fn line_indent(text: &str, at: usize) -> &str {
    let before = text.get(..at).unwrap_or_default();
    let line = before.rsplit('\n').next().unwrap_or_default();
    let line = line.strip_prefix(MARK).unwrap_or(line);
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// The objects along `path`, as far as they exist.
fn walk(plain: &str, path: &[&str]) -> Result<Vec<Object>, Unfit> {
    let mut levels = Vec::with_capacity(path.len());
    let mut at = space(plain.as_bytes(), 0);
    for name in path {
        let object = object(plain, at, name)?;
        let next = object.wanted.as_ref().map(|member| member.value.start);
        levels.push(object);
        match next {
            Some(next) => at = next,
            None => break,
        }
    }
    Ok(levels)
}

/// Reads the members of the object that opens at `at`. A name that is there
/// twice is refused: which one the app takes is not ours to guess.
fn object(plain: &str, at: usize, wanted: &str) -> Result<Object, Unfit> {
    let bytes = plain.as_bytes();
    if bytes.get(at) != Some(&b'{') {
        return Err(Unfit);
    }
    let mut found = Object {
        open: at,
        close: at,
        before: None,
        wanted: None,
        last: None,
        members: 0,
    };
    let mut next = space(bytes, at + 1);
    while bytes.get(next) != Some(&b'}') {
        let key = next..string_end(bytes, next).ok_or(Unfit)?;
        let colon = space(bytes, key.end);
        if bytes.get(colon) != Some(&b':') {
            return Err(Unfit);
        }
        let start = space(bytes, colon + 1);
        let end = value_end(bytes, start).ok_or(Unfit)?;
        let named = is_named(plain.get(key.clone()).ok_or(Unfit)?, wanted);
        let member = Member {
            key,
            value: start..end,
            spaced: start > colon + 1,
        };
        if named {
            if found.wanted.is_some() {
                return Err(Unfit);
            }
            found.before = found.last.take();
            found.wanted = Some(member.clone());
        }
        found.last = Some(member);
        found.members += 1;
        next = space(bytes, end);
        if bytes.get(next) == Some(&b',') {
            next = space(bytes, next + 1);
        }
    }
    found.close = next;
    Ok(found)
}

fn is_named(key: &str, wanted: &str) -> bool {
    let inside = key.trim_matches('"');
    if inside.contains('\\') {
        serde_json::from_str::<String>(key).is_ok_and(|key| key == wanted)
    } else {
        inside == wanted
    }
}

fn value_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut at = start;
    let mut depth = 0_usize;
    loop {
        match bytes.get(at)? {
            b'"' => at = string_end(bytes, at)?,
            b'{' | b'[' => {
                depth += 1;
                at += 1;
            }
            b'}' | b']' => {
                depth = depth.checked_sub(1)?;
                at += 1;
            }
            _ if depth > 0 => {
                at += 1;
                continue;
            }
            // A number, `true`, `false` or `null`.
            _ => {
                let rest = bytes.get(at..)?;
                let end = rest.iter().position(|byte| {
                    matches!(byte, b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n')
                })?;
                return (end > 0).then_some(at + end);
            }
        }
        if depth == 0 {
            return Some(at);
        }
    }
}
