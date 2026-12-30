<div align="center">
  <img src="desktop/icons/128x128@2x.png" width="112" height="112" alt="Kaze Browser" />
  <h1>Kaze Browser</h1>

  <p><strong>A fast, private native browser built in Rust<br />with WebView2 on Windows and WebKit on macOS.</strong></p>

  <p><em>Based on Zephium (MPL-2.0)</em></p>

  <p>
    <a href="https://github.com/zyilzzz77/Kaze-Browser/releases"><img src="https://img.shields.io/github/v/release/zyilzzz77/Kaze-Browser?include_prereleases&label=release&color=blue" alt="Latest release" /></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-MPL--2.0-blue" alt="License: MPL-2.0" /></a>
    <img src="https://img.shields.io/badge/platform-macOS%20%7C%20Windows-lightgrey" alt="Platforms: macOS and Windows" />
  </p>

  <p>
    <a href="https://github.com/zyilzzz77/Kaze-Browser/releases/latest">Download</a> ·
    <a href="https://github.com/zyilzzz77/Kaze-Browser/issues">Issues</a> ·
    <a href="LICENSE">MPL-2.0 License</a>
  </p>
</div>

---

**Kaze Browser** is an open-source native browser built in Rust on your
operating system's own web engine: WebKit on macOS and WebView2 on Windows. It
is not a fork of Chromium or Firefox. It blocks ads and trackers natively, runs
Chrome extensions, supports customizable Start Pages with live weather and
encrypted Google Drive Cloud Sync, and exposes native Browser MCP tools for
local AI agents.

## Highlights

### Fast and light

- Native WebKit on macOS and WebView2 on Windows, so pages run on the engine
  your system already keeps up to date.
- Inactive tabs go to sleep and wake when you return, keeping memory low with
  many tabs open.
- A native ad and tracker blocker, on by default, built on Brave's
  [adblock-rust](https://github.com/brave/adblock-rust) with EasyList,
  EasyPrivacy and uBlock Origin's filters.

### Designed to live in

- Customizable Start Page with dynamic weather sky, custom wallpapers/GIFs,
  theme add-ons, and a clean `KAZE` wordmark.
- Vertical tabs in a quiet sidebar, with spaces, profiles, pinned tabs, folders
  and split view.
- Liquid Glass on macOS and Mica on Windows 11.
- Global launcher (`Ctrl Shift Space` on Windows, `⌘ ⇧ Space` on macOS) for
  tabs, history, notes, and commands.

### Private by default

- **No first-party telemetry.** Kaze has no first-party browsing telemetry.
  On Windows, Microsoft Edge WebView2 sends required diagnostic data to
  Microsoft; optional diagnostics follow Windows settings. Microsoft Defender
  SmartScreen can be toggled in Settings → Privacy.
- **No account needed.** History, tasks, notes, and browsing time stay on your
  device. Optional Google Drive Cloud Sync encrypts sensitive vault payloads
  client-side with Argon2id + AES-256-GCM before upload.
- **Private windows keep nothing** once they close.

## Build from source

Prerequisites:

- [Rust](https://rustup.rs) through `rustup` (toolchain pinned in
  [`rust-toolchain.toml`](rust-toolchain.toml)).
- Node.js, at the version in [`.node-version`](.node-version).
- pnpm, through Corepack: `corepack enable`.
- [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your
  platform.

```sh
git clone https://github.com/zyilzzz77/Kaze-Browser.git
cd Kaze-Browser
pnpm install --frozen-lockfile
pnpm dev
```

Development builds use their own `io.kazebrowser.app.dev` profile, so they do
not touch the data of an installed Kaze Browser (`io.kazebrowser.app`).

## Architecture

- Untrusted pages run in raw native WebViews, separated from the privileged
  Svelte interface that draws the browser chrome.
- A Rust core owns tabs, storage, the blocker, extensions, and native Browser
  MCP tooling.
- Each profile has its own isolated website data, history, session, and favicon
  storage.

Read more in [docs/architecture.md](docs/architecture.md) and
[docs/security-model.md](docs/security-model.md).

## Security

Please report vulnerabilities privately, not in a public issue. See
[SECURITY.md](SECURITY.md).

## License & Attribution

Kaze Browser is **Based on Zephium (MPL-2.0)** and licensed under the
[Mozilla Public License 2.0](LICENSE).

The bundled EasyList and EasyPrivacy filter lists are used under
[CC BY-SA 3.0](assets/blocker-seed/v1/LICENSE-CC-BY-SA-3.0.txt), and uBlock
Origin's filters and quick fixes, unmodified, under
[GPL-3.0](assets/blocker-seed/v1/LICENSE-GPL-3.0.txt); see
[the notice](assets/blocker-seed/v1/NOTICE) for attribution.

## Acknowledgements

Kaze Browser is based on [Zephium](https://github.com/zephium-browser/Zephium)
(MPL-2.0) and stands on [Tauri](https://tauri.app),
[Wry](https://github.com/tauri-apps/wry), Brave's
[adblock-rust](https://github.com/brave/adblock-rust),
[EasyList](https://easylist.to), and uBlock Origin's
[uAssets](https://github.com/uBlockOrigin/uAssets).
