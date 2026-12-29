# Browser MCP server

Coding agents on this computer, such as Claude Code, Codex CLI or Cursor, can
work in Zephium's live tabs through a server Zephium runs itself. It speaks the
Model Context Protocol, is off until the person switches it on, and works on
Windows only: elsewhere the settings are not offered and the server never starts.

`zephium-mcp` is the other direction, Zephium calling tools that others serve.

## Ownership

| Part | Owner |
| --- | --- |
| HTTP, sessions, limits, the tool table, the stdio bridge | `crates/zephium-browser-mcp` |
| Which Space and tabs an agent may reach, and every act on a tab | `crates/zephium-app/src/shell/outside_agent.rs` |
| Reading and driving a page | `crates/zephium-engine/src/page_agent.rs` and its Windows adapter |
| Settings, who may come in, starting and stopping, tool calls, requests to the person | `desktop/src/browser_mcp/` |
| Entries in the settings of other apps | `desktop/src/browser_mcp/apps/` |
| Starting without coming to the front | `desktop/src/background_launch.rs` |
| Preferences `mcp.enabled`, `mcp.port`, `mcp.space`, `mcp.allow-js`, `mcp.auto-start`, `mcp.devtools`, `mcp.devtools-sites`, `mcp.confirm-actions` | `crates/zephium-core/src/preferences.rs` |

`service.rs` has one task that starts and stops the server and alone writes the
list of who may come in; of several switches in a row only the last counts.
`roster.rs` connects an app and shuts it out, which takes both that list and the
app's own settings. `tools.rs` asks the shell first on every call and passes the
engine the storage identity the shell gave. `errand.rs` holds the tabs that a search
(`search.rs`, `results.rs`) and reading several pages (`pages.rs`) open and close again.
`change.rs` tells what an act made of its page, `yours.rs` remembers which tabs an
agent opened, `devtools.rs` guards network requests and `upload.rs` files. `handoff.rs`
holds what agents ask the person to do or to allow. `web_fetch.rs` owns lazy SSRF-vetted
native HTTP reads, `maps.rs` structured Google Maps/transit extraction and Nominatim lookup,
`payment.rs` strict single-use DPAPI blind-fill of saved cards, and `otp.rs` read-only
anti-prompt-injection webmail OTP extraction. `connection.rs` owns the connection file,
`stdio.rs` the bridge mode and `wake.rs` starting Zephium for it.

## Connecting an agent

Everything is under Settings > Connections > Browser MCP server. Each app that is
let in has a **grant**, a token of its own, so the person can cut off one app and
keep the others. There are three ways to get one.

- **Connect** is for the apps on this computer that Zephium knows. One click puts an
  entry named `zephium` into that app's settings, which starts Zephium's own program
  with `--mcp-stdio` and the app's id. The entry holds no token. Only that entry is
  changed, a copy of the old file stays beside it as `<name>.zephium-backup`, and a
  file that cannot be changed safely is left alone. Claude Code is set up through its
  own `claude mcp` command, because it rewrites its file while it runs. An app that
  is running may need a new session or a restart before it sees the entry.
- **Connect by address** is for an app that only takes an address,
  `http://127.0.0.1:47831/mcp`. The person allows one new app for five minutes, the app
  opens a page in the browser, and the person types the six digits Zephium shows on
  that page. The app then keeps its own token. One that was not used for 30 days is
  forgotten.
- **Other app** shows what to paste into an app by hand. All of those share one
  token. The stdio form, `--mcp-stdio` alone, holds none; the HTTP form has
  `Authorization: Bearer <token>` in the app's configuration.

The process behind `--mcp-stdio` (also accepted as `--mcp-stdio-bridge`), the bridge, opens no window and writes no file. It
reads the port and its app's token from the connection file and passes messages on to
the running Zephium. `ZEPHIUM_MCP_URL` and `ZEPHIUM_MCP_TOKEN` replace what it reads.
Only plain HTTP to this computer is accepted as an address.

## Built-in MCP Prompts, Resources & Skills Pack

- **8 Native MCP Prompts (`prompts/list`, `prompts/get`):** `zephium-master-guide`,
  `fast-web-research`, `research-maps-transit`, `social-publish-or-comment`,
  `login-and-otp-flow`, `safe-checkout-payment`, `account-signup-assisted`, and
  `page-debug-and-capture`. Served from compile-time static templates (available even
  while Zephium is closed via the stdio bridge).
- **4 Native MCP Resources (`resources/list`, `resources/read`):**
  `zephium://skills/guide` (embedded master `SKILL.md`, available offline),
  `zephium://tabs/open`, `zephium://tab/active`, and `zephium://downloads/recent`.
  Live resources strictly exclude Private Spaces, internal `zephium://` pages, local
  download directories, and sensitive URL query/fragment parameters.
- **Skills Pack (`desktop/src/browser_mcp/skills_pack.rs`):** Settings > Connections >
  Browser MCP server lets the person copy `SKILL.md` or install/update/remove it
  atomically for detected local agent harnesses (with full symlink/reparse-point chain
  guards and `.zephium-backup` on update).

### While Zephium is closed

The bridge itself answers an agent that connects or lists the tools, so opening an
agent does not open Zephium. A call to a tool does, once: Zephium starts minimized,
with its button in the taskbar, and takes the focus from nobody. It is Explorer that
starts it, not the bridge, so that it neither ends with the agent nor inherits its
environment or rights. The agent waits up to 25 seconds.

Zephium is not started when the server is off, when "Start Zephium when a connected
app needs it" is off, when the app was disconnected, or within a minute after the
person closed it. The time of closing is in the connection file, so that also holds for
an agent that had not used the browser yet. An app connected by address has no bridge
and so cannot start it.

The installer closes running bridges, as it closes Zephium, because they run the
program it replaces. It may not close one whose agent runs as administrator, so it asks
such a bridge to end by itself (`desktop/windows/installer-hooks.nsh`, `leave.rs`). After
an update the agent has to start its bridge again.

## What an agent can do

The tools list, open, switch, close and navigate tabs, search with the person's
own search engine, read a page as an outline or as text, read several addresses in one
call, take a picture, read the console, click, type, press keys, choose options, hover, drag,
scroll and wait, control sound and video, save a page as a PDF, put files into a page and
answer a dialog of the page. Running JavaScript and looking at network requests are
separate switches, both off by default, and their tools are listed only while they are on.
An agent sees a changed list when it asks for the tools again, which most do in a new
session; while Zephium is closed the bridge lists neither.

An agent works in the Space in front, or in the one the person pinned. A call that
names no tab means the tab in front of that Space. A tab in the background can be
read and used; only a picture needs it on screen. `browser_new_tab` shows the new tab
unless the agent passes `active: false`, which its description asks for. The tab of a
search or of `browser_read_pages` is closed again and, unless the person looked at it, not
kept in Recently Closed.

`browser_list_tabs` marks the tabs that this connection of the agent opened with
`yours`, and `browser_close_tab` with `yours: true` closes those and no other. The mark
is kept in memory: after a new session or a restart those tabs count as the person's.

`browser_click`, `browser_press_key`, `browser_select_option`, `browser_drag` and
`browser_type` with `submit` answer with the lines of the page that changed, at most
1,500 characters, or with the new address and title when the page became another.
`browser_snapshot` with `changes_only` tells what differs from the agent's own last
snapshot. A page counts as loaded once it has a title of its own, or 1.5 seconds later.

`browser_search` answers a list of up to 15 results with title, address, snippet and, where
the engine shows one, the date. The list is worked out from the page's headings, links and
text, not from an interface of the engine, so an engine that changes its page can bring
the older form back. `since` uses the parameter for age that Google and DuckDuckGo have;
for any other engine the answer says that it did not count.

When results cannot be told apart, the answer is text and links that together keep to `max_chars`. Links take
at most 40% of it and are twelve at most, without repeats and without the engine's own
pages; a redirect of the engine is replaced by where it leads. `browser_get_text` with
`article: true`, and `browser_read_pages` always, give the main text without menus, ads
and related links, and say so when a page has none and was read whole. A text that was cut
names a `next_offset`, from which `browser_get_text` reads on; with `find` it begins
just before the first match and says where the others are.
`browser_close_tab` takes several ids and tells which tabs stayed and why.

`browser_request_user_action` is for what only the person should do: signing in,
codes, checks for humans. The tab comes to the front and the main window shows who
asks and the agent's words, with Continue and Cancel. Most agents give up on one
request after a minute, so a call answers "still waiting" sooner. The notice stays
for five more minutes, and the same request joins it again. While an app signs in by
address, no such notice is shown and no new one is made, so that nobody types the
code where an agent asked for something.

### Files, dialogs and network requests

`browser_upload_file` takes full paths of ordinary files on a drive of this computer.
Network paths, folders and hidden streams are refused, and links are followed first, so
that the notice shows the file the page would get. The person confirms every upload in the
same notice as other requests. It names the files, their folders and the site in Zephium's
words and shows none of the agent's. The leave holds for those files as they were, that
field and that site: a file changed meanwhile, or another site in the tab, ends it.

`browser_handle_dialog` answers only a dialog that an act of an agent opened. Any other is
the person's, and an agent is told no more than that there is one.

`browser_network` records requests between `start` and `stop`, for ten minutes at most and
only while the tab stays on the site it began on. It works on `localhost`, `127.0.0.1` and
the sites listed under Settings, each name for itself alone. The address is checked on
every call and again against the site the record names. Cookies, sign-in headers and values
that look like secrets are taken out by the engine, which cannot know every secret a site
has: what remains can still be the person's own data.

`browser_save_pdf` writes into the download folder of the Space under a new name and tells
only that name. There is no tool that downloads a file from an address.

## Limits

- One server on 127.0.0.1, ports 1024 to 65535. A port in use is reported and not
  tried again until the person changes something or Zephium starts anew.
- Only programs that run as the person's own Windows account are answered. An agent
  under another account, or one in a virtual machine or a relay whose connections
  arrive as another account, is hung up on without a word.
- 32 connected apps, 16 sessions, 32 connections and 8 running calls. Calls on one tab
  run one after another.
- A call ends after 30 seconds, except for waits (15 seconds at most), reading several
  pages (34 seconds), uploads (50 seconds) and requests to the person (4 minutes at most).
- `browser_read_pages` takes six addresses and has three open at once;
  `browser_close_tab` takes 30 tabs.
- Five files in one upload, 100 MB each, and 50 sites open to network requests.
- Two open requests to the person, uploads included, one for each tab.
- Text is cut at the length the agent asked for, and at 120,000 characters.
- The page's DevTools channel is shared with the person's own DevTools; keys that
  copy or paste are refused, because the clipboard is the person's.

## Security model

What is enforced is in [the security model](security-model.md#browser-mcp-server).
In short: an agent let in acts in pages where the person is signed in. The list of
apps, the Space and the switch are what the person controls it by. None of this
stops a harmful program that already runs as the same Windows user. Private tabs, pages
of the browser itself and other Spaces do not exist for an agent. What a page says
is passed on marked as untrusted, but no marking stops a page from trying to talk
an agent into something; the person should watch what an agent does and use a
Space with only the logins it needs.

**Disconnect** beside an app takes back its grant: its sessions, running calls and
requests end at once, and it cannot come back until the person connects it again. If
its settings cannot be changed, the entry stays there and is told that it was
disconnected. An app that still has a grant while its settings do not show it, because
they cannot be read, were changed, or the app is gone, says "Still has access" and can be
disconnected all the same. **Disconnect** in the toolbar ends the sessions of all, and an agent that
still has a grant can come back. **New token** signs out the apps that were set up by
hand. **Stop** ends the server.

## Verifying a change

```sh
cargo test -p zephium-browser-mcp --locked
cargo test -p zephium-app --locked outside_agent
cargo test -p zephium-engine --locked page_agent
cargo test -p zephium-desktop --locked browser_mcp
cargo test -p zephium-core --locked preferences
cargo test -p zephium-core --locked navigation
cargo test -p zephium-desktop --locked background_launch
```

The desktop tests run the real server and the real bridge against a browser made
for tests. They say nothing about WebView2: the engine's ignored
`page_agent_windows_qualification` probe does, and needs an unlocked screen and
WebView2 on an isolated host. Nor do they cover the packaged program, whose
Windows subsystem differs from a development build. For that, start the built
program with `--mcp-stdio` and pipes for its input and output, and expect one JSON
line for each request and nothing else.

The start in the background has two ignored tests that need an unlocked screen. The
second also needs a program with an identity of its own, never the installed one, such
as the one from [the file workflow guide](file-workflows-windows-qa.md):

```powershell
cargo test -p zephium-desktop --lib --locked explorer_starts_a_program -- --ignored
$env:ZEPHIUM_PROBE_PROGRAM = "C:\path\to\zephium-desktop.exe"
$env:ZEPHIUM_PROBE_IDENTIFIER = "app.zephium.files-integration-qa"
cargo test -p zephium-desktop --lib --locked a_start_in_the_background -- --ignored --nocapture
```

It makes a profile for that identity and removes it again, and refuses to run when one
is there already. It checks that three bridges start one process, that this process
takes no focus and stays minimized while an agent works in it, and that the window comes
back in the size, and maximized or not, as it was closed.
