<p align="center">
  <img src="docs/images/banner.webp" width="100%" alt="rustdm: up to 16 connections, about 20 MB of memory, written in Rust. Claude, Codex, Cursor and Antigravity can handle your downloads: just paste the link.">
</p>

<p align="center">
  <img src="https://img.shields.io/badge/platform-Windows%20%C2%B7%20Linux-c9cbd0?style=flat-square&labelColor=232427" alt="Platform: Windows and Linux">
  <img src="https://img.shields.io/badge/written%20in-Rust-c9cbd0?style=flat-square&labelColor=232427" alt="Written in Rust">
  <img src="https://img.shields.io/badge/MCP-server%20built%20in-d6bdff?style=flat-square&labelColor=232427" alt="MCP server built in">
  <img src="https://img.shields.io/badge/license-GPL--3.0-c9cbd0?style=flat-square&labelColor=232427" alt="License: GPL-3.0">
</p>

<h3 align="center">A fast, lightweight download manager, built for you and your AI.</h3>

<p align="center">
rustdm splits big files across up to 16 connections and picks up where it left off when your network drops. It catches your browser's downloads and saves videos in the quality you pick. And you can just ask your AI: it finds the right file, downloads it with rustdm, and checks it.
</p>

<p align="center">
  <a href="https://github.com/chinthanasathyajithcs/rustdm/releases"><img src="docs/images/buttons/windows.png" height="42" alt="Download for Windows"></a>&nbsp;
  <a href="https://github.com/chinthanasathyajithcs/rustdm/releases"><img src="docs/images/buttons/linux.png" height="42" alt="Download for Linux"></a>&nbsp;
  <a href="https://chromewebstore.google.com/detail/hdfgdanbfiphfhnblakaenlbfedipepc"><img src="docs/images/buttons/browser.png" height="42" alt="Get the browser extension"></a>
</p>

<p align="center"><sub>Free and open source · No account, no ads, no tracking</sub></p>

<p align="center">
  <a href="#just-ask-your-ai"><b>Your AI</b></a> ·
  <a href="#from-your-browser"><b>Browser and videos</b></a> ·
  <a href="#fast-and-picks-up-where-it-left-off"><b>Speed</b></a> ·
  <a href="#download-while-you-sleep"><b>While you sleep</b></a> ·
  <a href="#why-rustdm"><b>Why rustdm</b></a> ·
  <a href="#install"><b>Install</b></a> ·
  <a href="#using-it"><b>Using it</b></a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-reduced-motion: reduce)" srcset="docs/images/ask-your-ai-still.webp">
    <img src="docs/images/ask-your-ai.webp" width="100%" alt="Two things you can ask your AI, one after the other. First, you paste Audacity's download page and say: I want to record my voice. Get me Audacity, and check it for viruses. It finds the newest version among 41 files, picks the right file for your PC, downloads it and checks it: no viruses found. Second, you paste a link and say: I need my presentation first. Slow down the game download until it's here. The game download drops to 0.5 MB/s while your presentation takes almost all of your internet, and then the game gets full speed again.">
  </picture>
</p>

## Just ask your AI

rustdm works with Claude, Codex, Cursor and Antigravity. Say what you want in your own words:

| You say | What happens |
|---|---|
| "I need Python on this PC." | It opens Python's download page, picks the newest one for your system, and downloads it. If the site publishes a SHA-256, the file is checked against it. |
| "Get every part of this, and unpack it." | All the parts land in one folder and are unpacked together once the last one is here, even if you close the AI app. If one is missing from the page, you hear which. `.rar` and `.7z` need 7-Zip on your computer. |
| "How long till the big one is done?" | How far it is, how fast it goes, and the time left. |

<p align="center">
  <img src="docs/images/how-ai-apps-work.webp" width="100%" alt="1: you paste links into your AI app and say: Save these 8 lectures in a folder called Week 3. Only the sound. 2: rustdm downloads them, 5 of 8 so far. 3: your AI app tells you all 8 are in Downloads\Week 3, as sound files.">
</p>

## From your browser

<p align="center">
  <img src="docs/images/browser.webp" width="100%" alt="Left: you click a file on a web page, and a note says Downloading in rustdm. Right: rustdm's Download button on a playing video offers 2160p (4K), 1080p and audio only, with their sizes.">
</p>

The extension for Chrome, Edge, Brave and Vivaldi hands your downloads to rustdm together with your cookies for that site, so files behind a sign-in work too. On a playing video, its button shows the qualities and their sizes before you pick one.

## Fast, and picks up where it left off

<p align="center">
  <img src="docs/images/speed.webp" width="100%" alt="One file, filled from up to 16 places at once: a 12 GB file as its pieces, 65% of them done, with 16 connections at work in different places.">
</p>

A connection that finishes early takes over half of what the slowest one has left. After a pause, a crash, a lost network or a restart, the download goes on from where it was. New downloads open 8 connections; you can set 1 to 16.

## Download while you sleep

<p align="center">
  <img src="docs/images/while-you-sleep.webp" width="100%" alt="A 62 GB file, downloaded while you slept. 22:40: you tell your AI to start it at midnight and stop at 6, because your internet is free then. 0:00: it starts by itself. 4:06: the server is busy; it waits a little and asks again. 6:00: it stops by itself with 71% on your disk. Nothing is downloaded by day. 22:15: you say, same again tonight. 2:27: Downloaded.">
</p>

Some internet plans are cheaper or free at night. Tell your AI the hours, or set them yourself. rustdm downloads only between them. Leave the PC on and plugged in: it won't fall asleep by itself while something is downloading, or due to start within 12 hours.

## All your downloads in one place

<p align="center">
  <img src="docs/images/dashboard.webp" width="94%" alt="The rustdm dashboard: seven downloads with their progress, size, speed and time left, and below them the selected download's pieces and its 16 connections">
</p>

The dashboard runs in a terminal window, with the keyboard or the mouse. Close it, and your downloads keep going in the background.

## Why rustdm?

<p align="center">
  <img src="docs/images/why-rustdm.webp" width="100%" alt="Up to 15 times your browser's speed, and your AI can control it. From a server that limits each connection, a browser with 1 connection is 1×, and rustdm with 16 connections is 15×. You ask your AI for Python, and rustdm downloads it; this works with Claude, Codex, Cursor and Antigravity. If the internet drops, the download goes on by itself from where it was.">
</p>

| | rustdm | IDM |
|---|---|---|
| Made to work with your AI | **Yes** | No |
| Price | **Free** | 30-day trial, then paid |
| Works on | **Windows and Linux** | Windows |
| Open source | **Yes** | No |

## Install

### Windows

1. Download `rustdm-setup-<version>.exe` from the [Releases](https://github.com/chinthanasathyajithcs/rustdm/releases) page and run it. Install it just for you (no administrator rights needed) or for everyone on this PC.
2. Pick what it sets up: shortcuts, the `rdm` command, and starting rustdm in the background, now and each time you log in.
3. Open rustdm. The first time, it asks which browsers and AI apps to connect. For a browser, it opens the [rustdm extension](https://chromewebstore.google.com/detail/hdfgdanbfiphfhnblakaenlbfedipepc) in the Chrome Web Store for you to add, and says when the browser is connected. You can change all of this later in **Settings**.
4. A short guide then shows you around. Press `?` and then `g` to see it again.

> **The setup isn't signed yet**, so Windows may warn you before it runs: choose **More info**, then **Run anyway**.

### Linux

1. Download the package for your system from the [Releases](https://github.com/chinthanasathyajithcs/rustdm/releases) page and install it:
   ```text
   sudo apt install ./rustdm_<version>_amd64.deb     # Ubuntu, Debian, Linux Mint
   sudo dnf install ./rustdm-<version>.x86_64.rpm    # Fedora
   ```
2. The package connects rustdm to Chrome, Chromium and Edge. Open rustdm: the first time, it asks which browsers and AI apps to connect. You can change this later in **Settings**.

rustdm starts in the background when you log in, with a tray icon on desktops that show one (KDE, Xfce, Cinnamon, and GNOME with the AppIndicator extension). Open the dashboard from your app menu.

### Connect your AI

The first time you open rustdm, it lists the AI apps on your computer and connects the ones you choose. Later you find them in **Settings**. One command does the same for all of them:

```text
rdm mcp install
```

Another app, or no install window? See [More about your AI](#more-about-your-ai).

<details>
<summary>Check the setup file, add the extension by hand, or remove rustdm</summary>
<br>

- **Check the setup file:** compare `Get-FileHash rustdm-setup-<version>.exe` in PowerShell with the `.sha256` file beside it on the Releases page.
- **Add the extension by hand:** the Chrome Web Store has the full version. If you can't open the store, add the copy that comes with rustdm under **Settings → Browsers**.
- **Remove it from Windows:** uninstall it from Windows' **Apps** settings. It asks whether to delete your queue and settings in `%LOCALAPPDATA%\rustdm` too; the files you downloaded always stay.
- **Remove it from Linux:** run `sudo apt remove rustdm` or `sudo dnf remove rustdm`; your queue and settings stay in `~/.local/state/rustdm` until you delete them.
</details>

## Everything else it does

- **Queue:** set how many downloads run at once, and which come first.
- **Speed:** cap everything together, or one download alone.
- **Schedule:** start or pause a download by itself, at a time you set.
- **Sleep:** while rustdm has work to do, the PC falls asleep by itself only when the internet has been gone for 30 minutes. Pressing Sleep or closing the lid still puts it to sleep.
- **Folders:** pick where each browser download goes and have the folder remembered for each file type, or have files sorted into Images, Video, Music, Documents, Compressed and Programs.
- **Network trouble:** slow connections are reopened, and busy servers are asked again politely. If your internet goes away, downloads wait for it and go on by themselves when it is back.
- **Archives:** press `u` to unpack a download, also before it is finished. Settings can do it for every archive. `.rar` and `.7z` need [7-Zip](https://www.7-zip.org) (the `7zip` package on Linux).
- **Videos:** the quality you pick, or only the sound. Streams that come in pieces (HLS and DASH) are joined into one file.
- **Tray icon:** see what is downloading, pause or resume everything, and get a notification when a download finishes or fails.
- **Browsers:** turn catching off for any site, or pause it for a while.
- **Updates:** rustdm looks for a new version once a day and tells you with a notification, again every week until you update. Press **Update now**, and it downloads the new version, checks that it really comes from rustdm, installs it and opens again. Nothing is installed before you say so, and your downloads and settings stay.

## Using it

Open **rustdm** from its shortcut or your app menu.

| Key | Does |
|---|---|
| `a` or paste | Add downloads |
| `p` `r` `c` `x` | Pause, resume, cancel, remove |
| `Enter` | Pick a video's quality, or answer a download that waits for you |
| `s` `l` `?` | Settings, Logs, Help |
| `q` / `Q` | Close the dashboard (downloads keep going) / stop rustdm |

Everything is also a command, for PowerShell, a terminal or your scripts:

```text
rdm add https://example.com/big.iso --dir D:\ISOs
rdm list
rdm speed dl_3 1M
rdm schedule dl_3 --start 00:00 --pause 06:00
rdm limits --max-active 2 --max-speed 5M
rdm find https://www.python.org/downloads/
```

`rdm <command> --help` explains each one.

<details>
<summary>A browser download that asks where to save</summary>
<br>
<p align="center">
  <img src="docs/images/save-this-download.webp" width="86%" alt="The Save this download window: the file's name, the folder with a Browse button, a Don't ask again box, and the buttons Start, Later and Cancel">
</p>
</details>

## More about your AI

### More you can ask

| You say | What happens |
|---|---|
| "What's behind this link?" | The file's name and size, or a video's length and qualities, before anything is downloaded. |
| "This link expired. Here's a new one." | The download goes on from where it stopped. |

### Does your AI app have to stay open?

You can close your AI app after asking. Start times, stop times and timed speed limits are kept by rustdm. Only requests like "until it's here" or "when it's done" need the app to stay open.

### You stay in control

- Your AI controls only the downloads it started, and never uses your browser's sign-ins.
- When you ask, it can also slow down your other downloads. It can't pause, cancel or open them. To stop this, turn off **AI can slow any download** in Settings.
- It needs your OK before it saves anywhere outside your download folder.
- Turn on **Ask before AI downloads** in Settings to OK every one yourself.
- The **Logs** screen shows what each app did, and when.
- A virus scan happens when you ask for it, and only reports. Nothing is moved or deleted.

<details>
<summary>Connect another AI app by hand</summary>
<br>

If Claude Desktop shows no install window, or you use another AI app, open **Settings → Other AI apps** in rustdm (or run `rdm mcp files`). The `ai-apps` folder it shows has the Claude Desktop extension (`rustdm.mcpb`), a ready `mcp.json` for apps that read `mcpServers`, and the steps.
</details>

<details>
<summary>Pages with many parts, and files behind a button</summary>
<br>

Give your AI a download page and rustdm lists the files on it before anything is downloaded: numbered parts are grouped, a missing part is named, and ads and link shorteners are left out.

Some parts open only in your browser, behind a file host's button or a browser check. They open there as tabs, a few at a time. You press each site's download button, and rustdm catches every part into one folder.

`rdm find <page>` shows the same list in a terminal.
</details>

## Privacy

rustdm talks only to the servers you download from, to GitHub (a daily update check, an update when you ask for it, the video helper tools, and a look whether your internet is there when a download has network trouble), and to your browser and AI apps on your own computer. The extension has its own [privacy policy](PRIVACY.md).

## What's next

<p align="center">
  <img src="docs/images/whats-next.webp" width="100%" alt="A desktop window: your downloads and their pieces, in a real window. Firefox: rustdm catches your downloads and videos there too. Torrents: magnet links and .torrent files, in the same list. And after that: playlists and subtitles, and a resume that keeps half-finished pieces too.">
</p>

Want something else? [Tell me what you'd use it for](https://github.com/chinthanasathyajithcs/rustdm/issues/new).

## License

rustdm is free software under the [GNU General Public License v3.0](LICENSE) or later. Copyright (C) 2026 ChinthanaSathyajith.
