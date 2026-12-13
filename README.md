<p align="center">
  <img src="docs/images/banner.png" width="100%" alt="rustdm: a light, honest download manager for Windows, written in Rust">
</p>

<p align="center">
  <img src="https://img.shields.io/badge/platform-Windows-3a3a3a?style=flat-square" alt="Platform: Windows">
  <img src="https://img.shields.io/badge/written%20in-Rust-3a3a3a?style=flat-square" alt="Written in Rust">
  <img src="https://img.shields.io/badge/license-GPL--3.0-3a3a3a?style=flat-square" alt="License: GPL-3.0">
</p>

rustdm downloads big files fast over many connections, picks up where it left off after a crash or a dropped link, catches downloads and videos from Chrome and Edge, and lets AI apps such as Claude download for you, with rules you control. It has no ads and no telemetry, and when something goes wrong it says what happened in plain words.

![The rustdm dashboard: a list of downloads with their progress, and the selected download's segment map and connections](docs/images/dashboard.png)

## What it does

- **Fast downloads.** Each file is split across up to 16 connections. When one connection finishes its part, it takes over half of the slowest connection's remaining part, so the link stays busy until the end. Parts are written straight into the final file.
- **Never starts over for nothing.** Pause, close the window, lose the network or restart Windows: the download carries on from where it stopped once rustdm runs again. Slow or silent connections are reopened by themselves, and busy servers are retried politely.
- **A queue in the background.** Downloads run in `rdmd`, a small background program, so they keep going when the window closes. Choose how many run at once, cap the total speed or one download's speed, and reorder the queue.
- **Your browser hands downloads over.** With the rustdm extension, a download in Chrome or Edge comes to rustdm with its cookies, so files behind a sign-in work too. rustdm opens and asks where to save the file (you can turn that off).
- **Videos.** A button on a playing video offers its qualities. YouTube and other sites go through [yt-dlp](https://github.com/yt-dlp/yt-dlp), and HLS and DASH streams are joined into one file with ffmpeg. rustdm fetches and checks both tools itself.
- **AI apps can download for you.** Claude Desktop, Claude Code, Codex, Cursor and Antigravity can start, watch, pause and cancel downloads through rustdm's [MCP](https://modelcontextprotocol.io) server. An AI only sees its own downloads, never uses your browser sign-ins, and asks first before saving outside your download folder. You can make every AI download wait for your OK, and the Logs screen shows what each app did.
- **Sort by type.** Optionally, new files go into `Video`, `Music`, `Documents`, `Compressed` or `Programs` inside your download folder.
- **A tray icon** shows what is downloading, and Windows tells you when a download finishes or fails.
- **Stays up to date.** rustdm checks for a new version once a day and tells you. `rdm update` installs it, and `rdm update --undo` goes back.

![A browser download waits while rustdm asks where to save it](docs/images/where-to-save.png)

## What it doesn't do

- No torrents and no FTP: rustdm downloads over HTTP and HTTPS.
- No DRM-protected video (Netflix, Spotify and the like), and no live streams.
- No Firefox extension yet; Chrome and Edge only.
- Windows first. The engine, the daemon and the dashboard also build on Linux, but the installer, the tray and the browser connection are Windows only.

## Install

1. Download `rustdm-setup-<version>.exe` from the [Releases](https://github.com/chinthanasathyajithcs/rustdm/releases) page and run it. It installs for your Windows user only (no administrator needed) into `%LOCALAPPDATA%\Programs\rustdm`.
2. Choose what it sets up: Start menu and Desktop shortcuts, the connection to Chrome and Edge, the AI apps it finds, and starting rustdm in the background.
3. To catch downloads in the browser, load the extension: open `chrome://extensions` (or `edge://extensions`), turn on **Developer mode**, choose **Load unpacked**, and pick the `extension` folder inside the install folder.

To remove rustdm, uninstall it from Windows' **Apps** settings. Your download queue and settings stay in `%LOCALAPPDATA%\rustdm`; delete that folder too if you want them gone.

## Using it

Double-click **rustdm** to open the dashboard. It works with the keyboard and the mouse:

| Key | Does |
|---|---|
| `a` (or paste links) | Add downloads: folder, file name, connections and speed cap are filled in |
| `p` / `r` / `c` / `x` | Pause, resume, cancel, remove |
| `v` | Speed cap for the selected download |
| `o` | Open the download's folder |
| `Enter` | Choose a video's quality, answer a download that waits for you |
| `s` / `l` / `?` | Settings, Logs (with the AI activity), Help |
| `q` / `Q` | Close the dashboard (downloads keep going) / stop rustdm |

**Settings** has the number of downloads at once, the total speed cap, the folder, connections and speed cap for new downloads, "Ask where to save", "Sort by file type", the helper tools, "Ask before AI downloads", and one row per AI app (`i` sets it up, `x` removes it).

### From the command line

Everything the dashboard does is also a command, for scripts:

```text
rdm add https://example.com/big.iso --dir D:\ISOs   add to the queue (starts rdmd if needed)
rdm list                                             every download, in queue order
rdm pause dl_3 / rdm resume dl_3 / rdm cancel dl_3
rdm limits --max-active 2 --max-speed 5M             2 at once, 5 MiB/s in total
rdm defaults --sort-by-type on --ask-where-to-save off
rdm mcp install                                      connect the AI apps on this computer
rdm browser install                                  connect Chrome and Edge
rdm tools                                            yt-dlp, ffmpeg and deno: versions, update, roll back
rdm update --check                                   is a newer rustdm out?
```

`rdm <command> --help` explains each one.

## Privacy

rustdm sends nothing about you anywhere. It only talks to:

- the servers you download from;
- GitHub: once a day to see whether a newer rustdm is out, and to fetch the helper tools for videos;
- your AI apps and your browser, only on your own computer, through a pipe only your Windows user can open.

## Build from source

You need [Rust](https://rustup.rs) (stable).

```bash
cargo build --release          # rdm, rdmd, rdm-nmhost and rdm-tray in target/release
cargo test --features testing  # the whole test suite, against local test servers
cargo clippy --all-targets --features testing -- -D warnings
```

The Windows setup file is built with [Inno Setup 6](https://jrsoftware.org/isinfo.php): `iscc /DAppVersion=0.1.0 installer\rustdm.iss`. The extension's own tests run with `node --test "extension/test/*.test.js"`.

## License

Copyright (C) 2026 ChinthanaSathyajith

rustdm is free software: you can redistribute it and/or modify it under the terms of the GNU General Public License as published by the Free Software Foundation, either version 3 of the License, or (at your option) any later version.

rustdm is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the [GNU General Public License](LICENSE) for more details.
