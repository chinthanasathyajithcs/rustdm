# Chrome Web Store listing

What is typed into the store's dashboard. Make the zip with `node packaging/chrome-store/pack.mjs`; it is written to `target/extension/`. The pictures are in `pictures/`.

## Store listing

**Name and summary** come from the manifest.

**Description**

```text
Send your browser's downloads to rustdm, a free and open source download manager for Windows and Linux.

This extension needs the rustdm program on your computer:
https://github.com/chinthanasathyajithcs/rustdm

WHAT IT DOES
• Catches downloads you start in the browser and hands them to rustdm, which asks where to save
• Passes your sign-in for that site along, so files behind a login still download
• Adds "Download with rustdm" when you right-click a link
• Shows a button on videos, so you can pick a quality
• Finds the files a page links to
• Opens the parts of a large file a few at a time, and catches each one
• Shows your running downloads, with pause all and resume all

YOU DECIDE
• Turn it off for one site or for the whole browser, or pause it for a while
• Web pages, small files and private windows stay with your browser
• If rustdm can't take a download, your browser carries on with it

WHAT IT DOESN'T DO
• It does not download from YouTube
• It does not download copy-protected video

PRIVACY
Everything goes to rustdm on your own computer and nowhere else. No ads, no account, no tracking.
```

**Category:** Tools. **Language:** English.

**Pictures:** `1-video-button.png`, `2-panel.png`, `3-where-to-save.png` (screenshots), `tile-440x280.png` (small promo tile), `extension/icons/icon128.png` (store icon).

**Homepage:** https://github.com/chinthanasathyajithcs/rustdm

**Support:** https://github.com/chinthanasathyajithcs/rustdm/issues

## Privacy

**Single purpose**

```text
Send downloads from the browser to the rustdm download manager on the same computer.
```

**Why each permission is needed**

| Permission | Reason |
| --- | --- |
| `downloads` | To see a download the browser starts, hand it to rustdm, and cancel the browser's own copy once rustdm has it. |
| `cookies` | To pass the cookies of the download's own site to rustdm, so a file that needs the user to be signed in can be downloaded. They go only to rustdm on the same computer. |
| `nativeMessaging` | To talk to the rustdm program on the same computer. It is the only place the extension sends anything. |
| `contextMenus` | To add "Download with rustdm" and "Download video on this page with rustdm" to the right-click menu. |
| `scripting` | To show the download button over videos, and to read the links of the open page when the user presses "Find files". Only files in the package are run. |
| `storage` | To keep the user's settings: catching on or off, the sites it is off for, and the last problem shown. |
| `webRequest` | To notice the video stream a page plays, so its button can offer it, and to notice submitted forms, so their downloads are left to the browser. Requests are never changed or blocked. |
| Host permission (all sites, optional) | A download can start on any site. The user is asked once, with a button in the panel; until then no download is caught and no cookie is read. |

**Remote code:** No, I am not using remote code.

**Data used** (tick these): Authentication information; Web history; Website content.

**Tick all three statements** about not selling data, not using it for other purposes, and not using it for lending.

**Privacy policy:** https://github.com/chinthanasathyajithcs/rustdm/blob/main/PRIVACY.md

## Notes for the reviewer

```text
The extension needs the rustdm program, which is free and open source: https://github.com/chinthanasathyajithcs/rustdm
Without it, the panel says that rustdm's browser host is not registered, and downloads stay with the browser.
To try it: install rustdm, open the extension's panel, press "Allow on all sites", then download any file over 1 MB.
```
