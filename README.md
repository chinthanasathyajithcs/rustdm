<p align="center">
  <img src="docs/images/banner.png" width="100%" alt="rustdm: up to 16 connections, about 20 MB of memory, written in Rust. Claude, Codex, Cursor and Antigravity can handle your downloads: just paste the link.">
</p>

<p align="center">
  <img src="https://img.shields.io/badge/platform-Windows%20%C2%B7%20Linux-0f3a5f?style=flat-square&labelColor=081634" alt="Platform: Windows and Linux">
  <img src="https://img.shields.io/badge/written%20in-Rust-0f3a5f?style=flat-square&labelColor=081634" alt="Written in Rust">
  <img src="https://img.shields.io/badge/MCP-server%20built%20in-0f3a5f?style=flat-square&labelColor=081634" alt="MCP server built in">
  <img src="https://img.shields.io/badge/license-GPL--3.0-0f3a5f?style=flat-square&labelColor=081634" alt="License: GPL-3.0">
</p>

<p align="center">
  <a href="#what-it-does"><b>Features</b></a> ·
  <a href="#let-your-ai-apps-download"><b>AI apps</b></a> ·
  <a href="#install"><b>Install</b></a> ·
  <a href="#using-it"><b>Using it</b></a> ·
  <a href="#roadmap"><b>Roadmap</b></a> ·
  <a href="#build-from-source"><b>Build</b></a>
</p>

<h3 align="center">A fast, lightweight download manager, built for you and your AI.</h3>

<p align="center">
Written in Rust, rustdm splits large files across up to 16 connections and picks up where it left off when your network drops. Its built-in MCP server is what sets it apart. Paste a link, or several, into your AI app and the downloads land in rustdm, where you can watch, pause or cancel them like any other. You decide what an AI may download, how, and where it's allowed to save.
</p>

<p align="center"><sub>Free, open source, and no tracking.</sub></p>

<p align="center">
  <img src="docs/images/dashboard.png" width="92%" alt="The rustdm dashboard: a list of downloads with their progress, and the selected download's segment map and connections">
</p>

## What it does

<table>
<tr>
<td width="50%" valign="top"><img src="docs/images/icons/fast.png" width="40"><br><b>Fast</b><br>Up to 16 connections per file. A connection that finishes takes over half of the slowest one's part, so the line stays busy to the end.</td>
<td width="50%" valign="top"><img src="docs/images/icons/resume.png" width="40"><br><b>Picks up where it left off</b><br>After a pause, a crash, a lost network or a restart. Slow connections are reopened and busy servers retried politely.</td>
</tr>
<tr>
<td valign="top"><img src="docs/images/icons/ai.png" width="40"><br><b>AI apps download for you</b><br>Claude, Codex, Cursor and Antigravity can start, watch, pause and cancel downloads through rustdm's MCP server.</td>
<td valign="top"><img src="docs/images/icons/browser.png" width="40"><br><b>Catches browser downloads</b><br>Chrome and Edge hand downloads over with their cookies, so files behind a sign-in work. rustdm asks where to save.</td>
</tr>
<tr>
<td valign="top"><img src="docs/images/icons/video.png" width="40"><br><b>Videos</b><br>A button on a playing video offers its qualities. HLS and DASH streams are joined into one file.</td>
<td valign="top"><img src="docs/images/icons/queue.png" width="40"><br><b>A queue in the background</b><br>Downloads keep going when the window closes. Set how many run at once, cap the speed, sort files by type.</td>
</tr>
<tr>
<td valign="top"><img src="docs/images/icons/tray.png" width="40"><br><b>Tray icon and notifications</b><br>See what is downloading, pause or resume everything, and get a notification when a download finishes or fails.</td>
<td valign="top"><img src="docs/images/icons/update.png" width="40"><br><b>Stays up to date</b><br>A daily check for a new version. <code>rdm update</code> installs it and <code>rdm update --undo</code> goes back.</td>
</tr>
</table>

## Let your AI apps download

<p align="center">
  <img src="docs/images/how-ai-apps-work.png" width="100%" alt="1: ask your AI app to download 12 PDFs into a new folder called Rust course. 2: rustdm downloads them. 3: your AI app tells you all 12 are in Downloads\Rust course.">
</p>

Run `rdm mcp install` once (the setup can do it for you), restart your AI app, and ask it to download a link. Your AI app gets rustdm's speed and resume, and you keep control:

- An AI app sees only the downloads it started, and never uses your browser's sign-ins.
- It asks you first before saving anywhere outside your download folder.
- Turn on **Ask before AI downloads** in Settings to OK every AI download yourself.
- The **Logs** screen shows what each app did, and when.

If Claude Desktop shows no install window, or you use another AI app, connect it by hand: the `ai-apps` folder inside the install folder has the Claude Desktop extension (`rustdm.mcpb`), a ready `mcp.json` for apps that read `mcpServers`, and the steps. The dashboard opens it under **Settings → Other AI apps**, and `rdm mcp files` says where it is.

Give your AI app a download page and rustdm lists the files on it before anything is downloaded: numbered parts grouped, a missing part named, ads and link shorteners left out, and a "Download" button page looked behind. Parts that only your browser can open (a file host's button or browser check) open there as tabs, a few at a time: you press each site's download button and rustdm catches every part into one folder. `rdm find <page>` shows the same list in a terminal.

## Install

### Windows

1. Download `rustdm-setup-<version>.exe` from the [Releases](https://github.com/chinthanasathyajithcs/rustdm/releases) page and run it. It asks whether to install for everyone on this PC (into Program Files, with one administrator prompt) or just for you (no administrator rights needed).
2. Pick what it sets up: shortcuts, the connection to Chrome and Edge, the AI apps it finds, and starting rustdm in the background.
3. To catch browser downloads, open rustdm. **Connect your browser** finds Chrome, Edge, Brave and Vivaldi, opens the [rustdm extension](https://chromewebstore.google.com/detail/hdfgdanbfiphfhnblakaenlbfedipepc) in the Chrome Web Store for you to add, and says when the browser is connected. Chrome and Edge also offer it by themselves the next time they start. The full version, with the video button on YouTube, comes with rustdm and is added by hand from the same window. It is always there under **Settings → Browsers**.

To remove rustdm, uninstall it from Windows' **Apps** settings. It asks whether to delete your queue and settings in `%LOCALAPPDATA%\rustdm` too; the files you downloaded always stay.

### Linux

1. Download the package for your system from the [Releases](https://github.com/chinthanasathyajithcs/rustdm/releases) page and install it:
   ```text
   sudo apt install ./rustdm_<version>_amd64.deb     # Ubuntu, Debian, Linux Mint
   sudo dnf install ./rustdm-<version>.x86_64.rpm    # Fedora
   ```
2. The package connects rustdm to Chrome, Chromium and Edge. To catch browser downloads, open rustdm and follow **Connect your browser**, or find it later under **Settings → Browsers**.
3. Run `rdm mcp install` to set up your AI apps.

rustdm starts in the background when you log in, with a tray icon on desktops that show one (KDE, Xfce, Cinnamon, and GNOME with the AppIndicator extension). Open the dashboard from your app menu; it runs in a terminal. To remove rustdm, run `sudo apt remove rustdm` or `sudo dnf remove rustdm`; your queue and settings stay in `~/.local/state/rustdm` until you delete them.

## Using it

Double-click **rustdm** to open the dashboard. It works with the keyboard and the mouse.

| Key | Does |
|---|---|
| `a` or paste | Add downloads |
| `p` `r` `c` `x` | Pause, resume, cancel, remove |
| `Enter` | Pick a video's quality, or answer a download that waits for you |
| `s` `l` `?` | Settings, Logs, Help |
| `q` / `Q` | Close the dashboard (downloads keep going) / stop rustdm |

Everything is also a command, for scripts:

```text
rdm add https://example.com/big.iso --dir D:\ISOs
rdm list
rdm limits --max-active 2 --max-speed 5M
rdm mcp install
rdm update --check
```

`rdm <command> --help` explains each one.

**Privacy.** rustdm talks only to the servers you download from, to GitHub (a daily update check and the video helper tools), and to your browser and AI apps on your own computer. See the [extension's privacy policy](PRIVACY.md).

## Roadmap

| | What's coming |
|---|---|
| <img src="https://img.shields.io/badge/next-5eead4?style=flat-square" alt="Next"> | **First release, v0.1**: the Windows setup and the Linux packages on the Releases page |
| <img src="https://img.shields.io/badge/next-5eead4?style=flat-square" alt="Next"> | **A desktop window** with the list, details and piece map; the terminal dashboard stays |
| <img src="https://img.shields.io/badge/next-5eead4?style=flat-square" alt="Next"> | **Firefox** extension |
| <img src="https://img.shields.io/badge/later-67e8f9?style=flat-square" alt="Later"> | **Torrents**: magnet links and `.torrent` files |
| <img src="https://img.shields.io/badge/later-67e8f9?style=flat-square" alt="Later"> | **More video**: playlists and channels, subtitles and thumbnails, picking a dubbed sound track |
| <img src="https://img.shields.io/badge/later-67e8f9?style=flat-square" alt="Later"> | **Smarter resume**: keep half-finished pieces across a pause |
| <img src="https://img.shields.io/badge/not%20planned-3a4a5f?style=flat-square" alt="Not planned"> | DRM-protected video (Netflix, Spotify and the like), live streams, FTP |

<details>
<summary><b>More pictures</b></summary>
<br>
<p align="center">
  <img src="docs/images/where-to-save.png" width="92%" alt="A browser download waits while rustdm asks where to save it">
</p>
</details>

## Build from source

You need [Rust](https://rustup.rs) (stable).

```bash
cargo build --release          # rdm (the whole program) in target/release
cargo test --features testing  # the whole test suite, against local test servers
```

The Windows setup file is built with [Inno Setup 6](https://jrsoftware.org/isinfo.php): `iscc /DAppVersion=0.1.0 installer\rustdm.iss`. The extension's tests run with `node --test "extension/test/*.test.js"`.

## License

rustdm is free software under the [GNU General Public License v3.0](LICENSE) or later. Copyright (C) 2026 ChinthanaSathyajith.
