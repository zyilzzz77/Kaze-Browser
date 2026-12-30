<div align="center">
  <img src=".github/assets/logo.png" width="112" height="112" alt="Kaze Browser" />
  <h1>Kaze Browser</h1>

  <p><strong>A fast, lightweight, deeply customizable browser built in Rust,<br />crafted with Liquid Glass aesthetics and native AI-agent support.</strong></p>

  <p>
    <a href="https://github.com/zyilzzz77/Kaze-Browser/releases"><img src="https://img.shields.io/github/v/release/zyilzzz77/Kaze-Browser?include_prereleases&label=release&color=blue" alt="Latest release" /></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-MPL--2.0-blue" alt="License: MPL-2.0" /></a>
    <img src="https://img.shields.io/badge/platform-Windows%2011%20%7C%20Windows%2010-lightgrey" alt="Platform: Windows 10 and 11" />
    <img src="https://img.shields.io/badge/built%20with-Rust%20%2B%20Tauri%202-orange" alt="Built with Rust and Tauri 2" />
  </p>

  <p>
    <a href="#start-page--liquid-glass">Features</a> ·
    <a href="#built-in-power-tools">Built-in Tools</a> ·
    <a href="#browser-mcp">Browser MCP</a> ·
    <a href="#download">Download</a> ·
    <a href="#build-from-source">Build from Source</a>
  </p>
</div>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/startpage-dark.webp" />
    <img src=".github/assets/startpage-light.webp" alt="Kaze Browser start page featuring the KAZE wordmark, custom wallpaper, clock, and Liquid Glass weather pill" width="960" />
  </picture>
</p>

<p align="center">
  <strong>Native speed. Brave's protection. Liquid Glass craft.</strong><br />
  Pure Rust performance with 800+ themes, on-demand wallpapers, Prism Downloader, LocalSend, and Browser MCP.
</p>

---

**Kaze Browser** is an open-source desktop browser built in Rust on your operating
system's native web engine (WebView2 on Windows). It is not a bloated fork of
Chromium or Firefox. It blocks ads and trackers natively, runs Chrome Web Store
extensions, opens online and local PDFs out of the box, and keeps idle overhead
near zero with an installer of ~30 MB.

Forked from [Zephium](https://github.com/zephium-browser/Zephium) (MPL-2.0), Kaze
strips away heavy workspace bloat to focus entirely on **pure browsing speed,
deep visual personalization, and native power tools**.

## Start Page & Liquid Glass

Make every New Tab feel like yours — with **0 MB idle RAM** and **Live
Preview-before-Apply** so you can test anything before committing.

<p align="center">
  <img src=".github/assets/customize-drawer.webp" alt="Kaze Browser Customize New Tab drawer showing 800+ color themes, unified Anime and 4K wallpaper search, layout controls, and weather settings" width="960" />
</p>
<p align="center"><sub>Preview themes, Japanese anime 4K wallpapers, animated GIFs, hero typography, and Liquid Glass weather live on your canvas before clicking Apply.</sub></p>

- **800+ Lightweight Color Themes (Offline, Zero Bloat):** Distilled from
  Catppuccin, Tinted Theming (Base16/Base24), and iTerm2 Color Schemes with
  automatic WCAG 2.1 contrast adaptation and favorite bookmarking.
- **Chrome, Edge, Brave & Firefox Theme Importer:** Import `.crx`, `.zip`, and
  `.xpi` browser themes natively in pure Rust — with strict theme-only security
  guards that reject executable scripts and extension payloads.
- **Unified Wallpaper & Animated GIF Gallery (On-Demand):** Search across
  **Japanese Anime 4K collections**, **Curated WebP (Catppuccin & Nordic)**,
  **Animated GIFs** (with automatic `?still=1` pause when hidden or idle),
  **Wallhaven SFW**, **Bing Daily UHD**, and **Local Uploads** from a single
  search bar — downloaded on-demand with zero installer bloat.
- **Custom Hero Layout & Typography:** Toggle the `KAZE` geometric wordmark or
  write your own custom hero text, choose from 6 zero-network font presets
  (including Editorial Serif, Technical Mono, and Pixel/Retro), and adjust size,
  alignment, and horizontal offset live.
- **Live Local Weather & Liquid Glass Pill:** Privacy-first local weather powered
  by Open-Meteo (opt-in location, auto-detect OFF by default), dynamic weather
  sky atmospheres, and a resizable **Liquid Glass** capsule designed to keep
  crisp white text legible over both dark nights and bright skies.

## Built-in Power Tools

Everything runs natively in pure Rust — no external runtimes, no background bloat.

<table>
  <tr>
    <td width="33%" valign="top">
      <strong>Prism Downloader</strong><br /><br />
      <sub>Built-in pure-Rust multi-connection download engine (v1.4.5) for fast, resumable, and reliable downloads directly inside Kaze without third-party helper apps.</sub>
    </td>
    <td width="33%" valign="top">
      <strong>LocalSend</strong><br /><br />
      <sub>Send and receive files effortlessly across devices on your local Wi-Fi network with native encrypted peer-to-peer transfers — no cloud upload required.</sub>
    </td>
    <td width="33%" valign="top">
      <strong>Encrypted Cloud Backup</strong><br /><br />
      <sub>Optional end-to-end encrypted settings and profile backup so your themes, preferences, and shortcuts stay safe across machines.</sub>
    </td>
  </tr>
</table>

## Browser MCP

Connect your favorite AI coding and desktop agents — **Claude Code, Claude
Desktop, Cursor, Windsurf, or Gemini CLI** — directly to your live Kaze Browser
over standard stdio Model Context Protocol (`kaze --mcp-stdio`).

- Inspect open tabs, read structured page snapshots, navigate, and automate
  multi-step workflows cleanly.
- **Human-in-the-loop safety:** Sensitive actions (logins, 2FA, CAPTCHAs, or
  submissions) pause automatically and hand control back to you.
- Runs purely locally over stdio — no cloud relay required.

## Browse

### Fast and light

- **Native WebView2 engine** on Windows, always kept patched and up to date by
  the OS.
- **Sleeping tabs** suspend inactive pages and wake them seamlessly when you
  return, keeping memory usage low even with dozens of tabs open.
- **Native ad & tracker blocker**, on by default, powered by Brave's
  [adblock-rust](https://github.com/brave/adblock-rust) with EasyList,
  EasyPrivacy, and uBlock Origin filters.
- **Built-in PDF viewing** for both online `https://` PDFs and local `.pdf` files
  (via address bar, drag-and-drop, `Ctrl+O`, or Windows *"Open with → Kaze Browser"*).

### Designed to live in

- Vertical tabs in a calm sidebar with spaces, profiles, pinned tabs, folders,
  and split view.
- Windows 11 Mica backdrop paired with Liquid Glass surfaces.
- Command launcher on `Ctrl Shift Space` to jump across tabs, history, and
  browser commands from anywhere.
- Fully customizable keyboard shortcuts.

### Extensions & Easy Migration

- Install extensions directly from the **Chrome Web Store**, including password
  managers, Dark Reader, Vimium, SponsorBlock, and developer tools.
- First-run onboarding imports bookmarks and essentials from Chrome, Edge,
  Brave, Firefox, Arc, and Zen.

## Private by Default

- **Zero Kaze telemetry.** Kaze Browser does not collect browsing history,
  prompts, or first-party analytics.
- **No account required.** History, themes, wallpapers, and preferences live
  locally on your device (`%APPDATA%\io.kazebrowser.app`).
- **Opt-in online features.** Weather auto-detection is OFF by default; wallpaper
  galleries only make network requests when you actively open the Gallery tab,
  enforcing strict HTTPS host allowlists and anti-SSRF guards.
- **Windows WebView2 & SmartScreen transparency:** On Windows, Microsoft Edge
  WebView2 sends required diagnostic data to Microsoft; optional diagnostics
  follow your Windows settings. Microsoft Defender SmartScreen is enabled by
  default and can be toggled in **Settings → Privacy** (takes effect after
  restarting Kaze). See
  [Microsoft's WebView2 data and privacy documentation](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/data-privacy).
- **Private windows leave nothing behind** once closed.

## Download

| Platform | Architecture | Installer / Store | Requires |
| -------- | ------------ | ----------------- | -------- |
| Windows | x64 | [`Kaze-Browser-Windows-x64-setup.exe`](https://github.com/zyilzzz77/Kaze-Browser/releases/latest) | Windows 10 or 11 |
| Windows (Store) | x64 | Microsoft Store *(MSIX — coming soon)* | Windows 10 or 11 |

> **SmartScreen Note:** Standalone GitHub `.exe` builds may show *"Windows
> protected your PC"* until code-signing/Microsoft Store MSIX distribution is
> live. Choose **More info → Run anyway**, or install via Microsoft Store once
> published.

All releases are available on the
[Releases page](https://github.com/zyilzzz77/Kaze-Browser/releases).

## Build from Source

Prerequisites:

- [Rust](https://rustup.rs) via `rustup` (toolchain pinned in
  [`rust-toolchain.toml`](rust-toolchain.toml)).
- Node.js (version pinned in [`.node-version`](.node-version)).
- `pnpm` via Corepack (`corepack enable`).
- [Tauri 2 prerequisites](https://v2.tauri.app/start/prerequisites/) (Microsoft
  C++ Build Tools & WebView2 on Windows).

```sh
git clone https://github.com/zyilzzz77/Kaze-Browser.git
cd Kaze-Browser
pnpm install --frozen-lockfile
pnpm dev
```

Development builds run under an isolated `io.kazebrowser.app.dev` profile so they
never touch your installed Kaze Browser data.

## Architecture

- Untrusted web content runs inside isolated native WebViews, cleanly separated
  from the privileged Svelte 5 browser frame.
- A pure-Rust core owns tabs, storage, adblocking (`adblock-rust`), extensions,
  Prism Downloader, LocalSend, Browser MCP, and the Start Page theme/media engine.
- Local media and thumbnails are served through strict internal custom protocols
  (`kaze-media://`, `kaze-preview://`) under tight Content Security Policy rules.
- Every profile maintains isolated website data, sessions, and storage.

## Contributing & Security

- Found a bug or have an idea? Open an issue or pull request on
  [GitHub](https://github.com/zyilzzz77/Kaze-Browser/issues).
- Please report security vulnerabilities privately via GitHub Security Advisories
  or see [SECURITY.md](SECURITY.md) instead of opening a public issue.

## License & Upstream Attribution

**Kaze Browser** is open-source software licensed under the
[Mozilla Public License 2.0 (MPL-2.0)](LICENSE).

Kaze Browser is a fork based on
**[Zephium](https://github.com/zephium-browser/Zephium)** (MPL-2.0). All
original MPL-2.0 notices and source code obligations are preserved in full.

Third-party attributions:

- **Ad & Tracker Lists:** EasyList & EasyPrivacy under
  [CC BY-SA 3.0](assets/blocker-seed/v1/LICENSE-CC-BY-SA-3.0.txt), and uBlock
  Origin filters under
  [GPL-3.0](assets/blocker-seed/v1/LICENSE-GPL-3.0.txt) (see
  [NOTICE](assets/blocker-seed/v1/NOTICE)).
- **Curated Color Themes:** [Tinted Theming](https://github.com/tinted-theming/schemes),
  [Catppuccin](https://github.com/catppuccin/palette), and
  [iTerm2-Color-Schemes](https://github.com/mbadolato/iTerm2-Color-Schemes)
  under the MIT License (see
  [STARTPAGE_THEMES_LICENSE.md](desktop/src/STARTPAGE_THEMES_LICENSE.md)).
- **Weather Data:** [Open-Meteo](https://open-meteo.com) (CC BY 4.0).

The **Kaze Browser** name and logo (as well as the upstream Zephium name and
logo) are not licensed under the MPL-2.0.

## Acknowledgements

Kaze Browser stands on [Zephium](https://github.com/zephium-browser/Zephium),
[Tauri](https://tauri.app), [Wry](https://github.com/tauri-apps/wry),
Brave's [adblock-rust](https://github.com/brave/adblock-rust),
[EasyList](https://easylist.to), uBlock Origin's
[uAssets](https://github.com/uBlockOrigin/uAssets), and the open-source theme &
wallpaper communities.
