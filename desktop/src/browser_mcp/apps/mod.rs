//! Puts Zephium into the settings of the person's AI apps, and takes it out.
//!
//! An app gets one entry, `zephium`, that starts this program with
//! `--mcp-stdio` and the app's own name. No token is in it. Everything else in
//! the file is the person's: it is kept to the byte, and what cannot be kept
//! is refused. No error here says what a file holds.

use std::path::{Path, PathBuf};

use serde_json::Value;

#[cfg(windows)]
mod access;
mod claude;
mod file;
mod json;
mod places;
mod toml;

#[cfg(all(test, windows))]
mod claude_tests;
#[cfg(test)]
mod json_tests;
#[cfg(all(test, windows))]
mod tests;
#[cfg(test)]
mod toml_tests;

pub(super) use places::Places;

use json::Json;

const NAME: &str = "zephium";
const FLAG: &str = "--mcp-stdio";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State {
    NotInstalled,
    Ready,
    Connected,
    /// Ours, but it starts a Zephium that is somewhere else.
    OldPath,
    /// An entry with our name that is not ours.
    Manual,
    Unreadable,
}

/// What the person has to do before the app sees a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum After {
    Nothing,
    NewSession,
    Restart,
    /// The app starts the server once it is trusted in its connector list.
    Trust,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Found {
    pub id: &'static str,
    pub name: &'static str,
    pub state: State,
    /// The file that is or would be changed, as the person reads it.
    pub file: String,
    pub after: After,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refused {
    NotInstalled,
    Unreadable,
    ChangedMeanwhile,
    NotWritten,
    CommandFailed,
}

/// The text cannot be read, or not changed without touching something else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Unfit;

/// How an entry starts a program.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    command: String,
    args: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    ClaudeCode,
    Codex,
    /// `command` and `args`.
    Plain,
    /// The same with `type: stdio`.
    Typed,
    Copilot,
    OpenCode,
    CommandCode,
}

struct App {
    id: &'static str,
    name: &'static str,
    after: After,
    shape: Shape,
    /// The object that holds the servers.
    servers: &'static str,
    installed: fn(&Places) -> bool,
    /// Every file that may hold the entry; a new one goes into the first.
    files: fn(&Places) -> Vec<PathBuf>,
}

const CLAUDE_PACKAGE: &str = "Claude_pzs8sxrjxfjjc";
const CODEX_PACKAGE: &str = "OpenAI.Codex_2p2nqsd0c76g0";

static APPS: [App; 16] = [
    App {
        id: "claude-code",
        name: "Claude Code",
        after: After::NewSession,
        shape: Shape::ClaudeCode,
        servers: "mcpServers",
        installed: |places| claude::program(places).is_some(),
        files: |places| vec![claude::settings(places)],
    },
    App {
        id: "codex",
        name: "Codex",
        after: After::NewSession,
        shape: Shape::Codex,
        servers: "mcp_servers",
        installed: |places| {
            places.program(&["codex.exe", "codex.cmd"]).is_some()
                || places.has_package(CODEX_PACKAGE)
        },
        files: |places| {
            let folder = places.codex_home.clone();
            vec![folder
                .unwrap_or_else(|| places.home.join(".codex"))
                .join("config.toml")]
        },
    },
    App {
        id: "claude-desktop",
        name: "Claude Desktop",
        after: After::Restart,
        shape: Shape::Plain,
        servers: "mcpServers",
        installed: |places| {
            places.has_package(CLAUDE_PACKAGE)
                || places.local.join(r"AnthropicClaude\claude.exe").is_file()
        },
        files: |places| {
            // The store app has a copy of its own once it wrote one.
            let own = places
                .package(CLAUDE_PACKAGE)
                .join(r"LocalCache\Roaming\Claude\claude_desktop_config.json");
            vec![if own.is_file() {
                own
            } else {
                places.roaming.join(r"Claude\claude_desktop_config.json")
            }]
        },
    },
    App {
        id: "cursor",
        name: "Cursor",
        after: After::Restart,
        shape: Shape::Typed,
        servers: "mcpServers",
        installed: |places| {
            places.has_program(r"cursor\Cursor.exe") || places.program(&["cursor.cmd"]).is_some()
        },
        files: |places| vec![places.home.join(r".cursor\mcp.json")],
    },
    App {
        id: "vscode",
        name: "VS Code",
        after: After::Nothing,
        shape: Shape::Typed,
        servers: "servers",
        installed: |places| {
            // Other editors made from VS Code bring a `code.cmd` as well.
            places.has_program(r"Microsoft VS Code\Code.exe")
                || places.path.iter().any(|folder| {
                    folder.join("code.cmd").is_file()
                        && folder
                            .parent()
                            .is_some_and(|above| above.join("Code.exe").is_file())
                })
        },
        files: |places| vec![places.roaming.join(r"Code\User\mcp.json")],
    },
    App {
        id: "antigravity",
        name: "Antigravity",
        after: After::Restart,
        shape: Shape::Plain,
        servers: "mcpServers",
        installed: |places| places.program(&["agy.exe"]).is_some() || has_antigravity(places),
        files: |places| vec![places.home.join(r".gemini\config\mcp_config.json")],
    },
    App {
        id: "opencode",
        name: "OpenCode",
        after: After::Restart,
        shape: Shape::OpenCode,
        servers: "mcp",
        installed: |places| {
            places.program(&["opencode.exe", "opencode.cmd"]).is_some()
                || places.has_program(r"@opencode-aidesktop\OpenCode.exe")
        },
        // It reads both, and the second wins.
        files: |places| {
            let folder = places.home.join(r".config\opencode");
            let (first, second) = (folder.join("opencode.json"), folder.join("opencode.jsonc"));
            match (first.is_file(), second.is_file()) {
                (true, true) => vec![first, second],
                (false, true) => vec![second],
                _ => vec![first],
            }
        },
    },
    App {
        id: "devin",
        name: "Devin",
        after: After::Restart,
        shape: Shape::Plain,
        servers: "mcpServers",
        installed: |places| places.has_program(r"Devin\Devin.exe"),
        files: |places| vec![places.home.join(r".codeium\windsurf\mcp_config.json")],
    },
    App {
        id: "kiro",
        name: "Kiro",
        after: After::Nothing,
        shape: Shape::Plain,
        servers: "mcpServers",
        installed: |places| places.has_program(r"Kiro\Kiro.exe"),
        files: |places| vec![places.home.join(r".kiro\settings\mcp.json")],
    },
    App {
        id: "command-code",
        name: "Command Code",
        after: After::NewSession,
        shape: Shape::CommandCode,
        servers: "mcpServers",
        installed: |places| places.program(&["commandcode.cmd"]).is_some(),
        files: |places| vec![places.home.join(r".commandcode\mcp.json")],
    },
    App {
        id: "gemini",
        name: "Gemini CLI",
        after: After::NewSession,
        shape: Shape::Plain,
        servers: "mcpServers",
        installed: |places| places.program(&["gemini.cmd"]).is_some(),
        files: |places| vec![places.home.join(r".gemini\settings.json")],
    },
    App {
        id: "qwen",
        name: "Qwen Code",
        after: After::NewSession,
        shape: Shape::Plain,
        servers: "mcpServers",
        installed: |places| places.program(&["qwen.cmd"]).is_some(),
        files: |places| vec![places.home.join(r".qwen\settings.json")],
    },
    App {
        id: "copilot",
        name: "GitHub Copilot CLI",
        after: After::NewSession,
        shape: Shape::Copilot,
        servers: "mcpServers",
        installed: |places| places.program(&["copilot.exe", "copilot.cmd"]).is_some(),
        files: |places| vec![places.home.join(r".copilot\mcp-config.json")],
    },
    App {
        id: "codebuddy",
        name: "CodeBuddy",
        after: After::NewSession,
        shape: Shape::Plain,
        servers: "mcpServers",
        installed: |places| places.program(&["codebuddy.cmd"]).is_some(),
        // It takes the first that exists and reads no other.
        files: |places| {
            let first = places.home.join(r".codebuddy\.mcp.json");
            let older = [r".codebuddy\mcp.json", ".codebuddy.json"];
            let existing = std::iter::once(first.clone())
                .chain(older.map(|name| places.home.join(name)))
                .find(|file| file.is_file());
            vec![existing.unwrap_or(first)]
        },
    },
    App {
        id: "zed",
        name: "Zed",
        after: After::Nothing,
        shape: Shape::Plain,
        servers: "context_servers",
        installed: |places| {
            places.has_program(r"Zed\zed.exe") || places.program(&["zed.exe"]).is_some()
        },
        files: |places| vec![places.roaming.join(r"Zed\settings.json")],
    },
    App {
        id: "workbuddy",
        name: "WorkBuddy",
        after: After::Trust,
        shape: Shape::Plain,
        servers: "mcpServers",
        installed: |places| places.workbuddy,
        // `.mcp.json` beside it is ignored.
        files: |places| vec![places.home.join(r".workbuddy\mcp.json")],
    },
];

/// Its folder has the version in its name.
fn has_antigravity(places: &Places) -> bool {
    let entries = |folder: &Path| std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries(&places.local.join("Programs"))
        .filter(|folder| {
            folder
                .file_name()
                .to_string_lossy()
                .starts_with("Antigravity")
        })
        .any(|folder| {
            entries(&folder.path()).any(|file| {
                let name = file.file_name().to_string_lossy().to_lowercase();
                name.ends_with(".exe") && !name.starts_with("unins")
            })
        })
}

fn app(id: &str) -> Option<&'static App> {
    APPS.iter().find(|app| app.id == id)
}

/// Every app we know, in the order they are shown. Blocks on the disk and
/// starts no program.
pub(super) fn look(places: &Places, program: &Path) -> Vec<Found> {
    let ours = program.to_str().unwrap_or_default();
    APPS.iter()
        .map(|app| {
            let (state, file) = if (app.installed)(places) {
                state_of(places, app, ours)
            } else {
                let file = (app.files)(places).into_iter().next();
                (State::NotInstalled, file.unwrap_or_default())
            };
            Found {
                id: app.id,
                name: app.name,
                state,
                file: places.shown(&file),
                after: app.after,
            }
        })
        .collect()
}

/// Writes the entry. Answers where the old file was kept, when there was one
/// to change.
pub(super) async fn install(
    places: &Places,
    program: &Path,
    id: &str,
) -> Result<Option<String>, Refused> {
    let app = app(id).ok_or(Refused::NotInstalled)?;
    let ours = program.to_str().ok_or(Refused::NotWritten)?.to_owned();
    let places = places.clone();
    if app.shape == Shape::ClaudeCode {
        return claude::install(&places, app, &ours, claude::LIMIT).await;
    }
    claude::blocking(move || {
        if !(app.installed)(&places) {
            return Err(Refused::NotInstalled);
        }
        // It starts servers through `cmd.exe`, which acts on these even
        // inside quotes.
        if app.shape == Shape::CommandCode && ours.contains(['&', '%', '^']) {
            return Err(Refused::NotWritten);
        }
        let files = (app.files)(&places);
        let mut holding = Vec::new();
        for file in &files {
            match state_in(app, file, &ours) {
                State::Unreadable => return Err(Refused::Unreadable),
                State::Ready => {}
                _ => holding.push(file),
            }
        }
        if holding.is_empty() {
            holding.extend(files.first());
        }
        let mut backup = None;
        for path in holding {
            backup = file::change(path, |text| written(app, text, &ours))?.or(backup);
        }
        Ok(backup.map(|backup| places.shown(&backup)))
    })
    .await
}

/// Takes our entry out again. One the person wrote with our name stays.
pub(super) async fn remove(places: &Places, id: &str) -> Result<(), Refused> {
    let app = app(id).ok_or(Refused::NotInstalled)?;
    if app.shape == Shape::ClaudeCode {
        return claude::remove(places, app, claude::LIMIT).await;
    }
    let places = places.clone();
    claude::blocking(move || {
        let mut result = Ok(());
        // One bad file must not keep the entry in the other.
        for path in (app.files)(&places) {
            if let Err(refused) = file::change(&path, |text| removed(app, text)) {
                result = Err(refused);
            }
        }
        result
    })
    .await
}

/// What the app's files say, and the file that says it. The last one with an
/// entry counts, as for the app.
fn state_of(places: &Places, app: &App, ours: &str) -> (State, PathBuf) {
    let mut found = (State::Ready, PathBuf::new());
    for (index, file) in (app.files)(places).into_iter().enumerate() {
        match state_in(app, &file, ours) {
            State::Unreadable => return (State::Unreadable, file),
            State::Ready if index > 0 => {}
            state => found = (state, file),
        }
    }
    found
}

fn state_in(app: &App, file: &Path, ours: &str) -> State {
    let limit = if app.shape == Shape::ClaudeCode {
        claude::MAX_BYTES
    } else {
        file::MAX_BYTES
    };
    file::read_text(file, limit)
        .and_then(|text| {
            state_in_text(app, text.as_deref().unwrap_or_default(), ours)
                .map_err(|Unfit| Refused::Unreadable)
        })
        .unwrap_or(State::Unreadable)
}

fn state_in_text(app: &App, text: &str, ours: &str) -> Result<State, Unfit> {
    let entry = if app.shape == Shape::Codex {
        match toml::get(text, app.servers, NAME)? {
            toml::Found::Nothing => return Ok(State::Ready),
            toml::Found::Other => None,
            toml::Found::Program(entry) => Some(entry),
        }
    } else {
        match json::get(text, &[app.servers, NAME])? {
            None => return Ok(State::Ready),
            Some(value) => entry_from(app.shape, &value),
        }
    };
    Ok(match entry {
        Some(entry) if entry.args == arguments(app.id) => {
            if same_program(&entry.command, &stored(app.shape, ours)) {
                State::Connected
            } else {
                State::OldPath
            }
        }
        _ => State::Manual,
    })
}

fn arguments(id: &'static str) -> [&'static str; 2] {
    [FLAG, id]
}

fn same_program(one: &str, other: &str) -> bool {
    let plain = |path: &str| path.replace('/', "\\").to_lowercase();
    plain(one) == plain(other)
}

/// The path as the app wants it. Command Code hands it to `cmd.exe` as it is,
/// which ends a bare path at a comma, at a bracket or at any kind of space.
fn stored(shape: Shape, program: &str) -> String {
    let plain = |char: char| char.is_alphanumeric() || "\\:._-".contains(char);
    if shape == Shape::CommandCode && !program.chars().all(plain) {
        format!("\"{program}\"")
    } else {
        program.to_owned()
    }
}

fn entry_from(shape: Shape, value: &Value) -> Option<Entry> {
    let texts = |value: &Value| {
        value
            .as_array()?
            .iter()
            .map(|item| item.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
    };
    if shape == Shape::OpenCode {
        let mut args = texts(value.get("command")?)?;
        return (!args.is_empty()).then(|| Entry {
            command: args.remove(0),
            args,
        });
    }
    Some(Entry {
        command: value.get("command")?.as_str()?.to_owned(),
        args: value.get("args").map_or(Some(Vec::new()), texts)?,
    })
}

/// The members of a new entry.
fn members(app: &App, ours: &str) -> Vec<(&'static str, Json)> {
    let text = |text: &str| Json::Text(text.to_owned());
    let command = || ("command", Json::Text(stored(app.shape, ours)));
    let list = arguments(app.id).map(str::to_owned).to_vec();
    match app.shape {
        Shape::OpenCode => {
            let mut whole = vec![ours.to_owned()];
            whole.extend(list);
            vec![
                ("type", text("local")),
                ("command", Json::List(whole)),
                ("enabled", Json::Flag(true)),
            ]
        }
        Shape::Copilot => vec![
            ("type", text("local")),
            command(),
            ("args", Json::List(list)),
            ("tools", Json::List(vec!["*".to_owned()])),
        ],
        Shape::CommandCode => vec![
            ("transport", text("stdio")),
            command(),
            ("args", Json::List(list)),
            ("enabled", Json::Flag(true)),
        ],
        Shape::Typed => vec![
            ("type", text("stdio")),
            command(),
            ("args", Json::List(list)),
        ],
        Shape::Plain | Shape::ClaudeCode | Shape::Codex => {
            vec![command(), ("args", Json::List(list))]
        }
    }
}

/// The text with our entry, or `None` when it is there already.
fn written(app: &App, text: &str, ours: &str) -> Result<Option<String>, Unfit> {
    let state = state_in_text(app, text, ours)?;
    if state == State::Connected {
        return Ok(None);
    }
    if app.shape == Shape::Codex {
        let entry = Entry {
            command: ours.to_owned(),
            args: arguments(app.id).map(str::to_owned).to_vec(),
        };
        return toml::set(text, app.servers, NAME, &entry).map(Some);
    }
    let members = members(app, ours);
    if state != State::OldPath {
        return json::set(text, &[app.servers, NAME], &Json::Object(members)).map(Some);
    }
    // Ours from before: what the person set beside it since then stays.
    let mut text = text.to_owned();
    for (name, value) in members {
        text = json::set(&text, &[app.servers, NAME, name], &value)?;
    }
    Ok(Some(text))
}

fn removed(app: &App, text: &str) -> Result<Option<String>, Unfit> {
    match state_in_text(app, text, "")? {
        State::Connected | State::OldPath if app.shape == Shape::Codex => {
            toml::remove(text, app.servers, NAME)
        }
        State::Connected | State::OldPath => json::remove(text, &[app.servers, NAME]),
        _ => Ok(None),
    }
}
