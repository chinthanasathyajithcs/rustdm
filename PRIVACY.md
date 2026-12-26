# Privacy policy for the rustdm browser extension

Last changed: 26 December 2026

The rustdm extension sends downloads from your browser to rustdm, a program on your own computer. It has no server, no account, no ads and no tracking. The people who make rustdm receive nothing from it.

## What the extension reads, and why

| What | When | Why |
| --- | --- | --- |
| The address, name and size of a download, and the page it came from | When your browser starts a download, or you choose **Download with rustdm** | So rustdm can download the file |
| Your cookies for the site of that download, and your browser's name and version | At the same moments, and only after you allow access to all sites | So files that need you to be signed in still download |
| The address and title of a page with a video, and the cookies for that site | When you use the video button or its right-click item, and when your pointer rests on a video or its button | So rustdm can list the video's qualities |
| Which video YouTube's player shows, or which one a preview links to | At the same moments, on YouTube only | So the button offers the video you point at |
| The addresses of video streams a page plays, and of pages that forms were sent to | While the page is open, only after you allow access to all sites | To find a page's video, and to leave form downloads to the browser |
| The links on the open page, with their words | When you press **Find files** | So rustdm can list the files the page offers |
| That this browser has the extension | When the browser starts, and at most every 10 minutes while you use it | So rustdm can show which browsers are connected |
| From rustdm: the names and progress of the downloads this browser sent | While they run, and when you open the panel | To show their number on the button and their list in the panel |

The extension does not run in private windows.

## Where it goes

- **To rustdm on your computer, and nowhere else.** The extension talks to it through the browser's own channel for local programs (native messaging).
- rustdm then contacts the site you are downloading from. It sends a site's cookies only to the sites they belong to, as your browser does.
- Nothing is sold, shared with advertisers or used to build a profile. Nobody else reads it.

## What is kept

- **In the browser:** your settings, the sites you turned catching or the video button off for, and the last problem shown in the panel. Stream addresses and open part pages are kept in memory only, until the browser closes. Removing the extension deletes all of it.
- **In rustdm:** the download list, with each file's address and the page it came from. Cookies are kept only while a download needs them. On Windows they are encrypted for your Windows account; on Linux they are in a file only your user can read. Removing a download from the list deletes its record.

## Your choices

- Turn catching off for one site or for the whole browser, or pause it, in the extension's panel.
- Turn the video button off there too.
- Take back access to all sites in your browser's extension settings. Without it the extension reads no cookies and catches no downloads; **Download with rustdm** still works.

## Google's rules

The use of information received from Chrome's APIs follows the [Chrome Web Store User Data Policy](https://developer.chrome.com/docs/webstore/program-policies/user-data-faq), including the Limited Use requirements.

## Questions

Open an issue at [github.com/chinthanasathyajithcs/rustdm/issues](https://github.com/chinthanasathyajithcs/rustdm/issues). Changes to this policy are made in this file, where its history can be seen.
