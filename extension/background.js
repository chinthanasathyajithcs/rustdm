// Browser event wiring: the only Chrome-specific file. The decisions live in lib/.

import { buildDownloadMessage, buildMenuMessage, dedupeCookies, isWebUrl } from './lib/contract.js';
import { createHello } from './lib/hello.js';
import { describeError, request } from './lib/native.js';
import { pageKey, recordFor, wantFor, withRecord, withoutTab } from './lib/parts.js';
import { recordPost, shouldTakeOver } from './lib/takeover.js';
import { offReason } from './lib/site-video.js';
import { PAGE_MENU_ID, installVideo } from './video.js';

const ALL_URLS = { origins: ['<all_urls>'] };
const MENU_ID = 'rustdm-download-link';
const BADGE_MS = 4000;
// A worker that just woke has an event to handle first.
const HELLO_AFTER_MS = 3000;
const OK_SHOWN_AT = 'okBadgeShownAt';
const OK = '#4d4d4d';
const RED = '#cf222e';

const recentPosts = new Map();
let nextMessageId = 1;
// Downloads being handed over now; the extension doesn't reload meanwhile.
let handing = 0;
async function whileHanding(work) {
  handing += 1;
  try {
    await work;
  } finally {
    handing -= 1;
  }
}

const send = (host, message) => chrome.runtime.sendNativeMessage(host, message);

async function loadSettings() {
  let enabled = true;
  let offSites = [];
  try {
    const stored = await chrome.storage.local.get({ enabled: true, catchOffSites: [] });
    enabled = stored.enabled !== false;
    offSites = Array.isArray(stored.catchOffSites) ? stored.catchOffSites : [];
  } catch {
    // Storage unavailable: keep the defaults (on, every site).
  }
  // A pause lives in session storage, so a browser restart ends it.
  const session = await chrome.storage.session.get('pausedUntil').catch(() => ({}));
  const pausedUntil = session?.pausedUntil;
  const granted = await chrome.permissions.contains(ALL_URLS).catch(() => false);
  return { enabled, granted, pausedUntil, offSites };
}

async function clearOkBadge() {
  if ((await chrome.action.getBadgeText({})) === 'OK') {
    await chrome.action.setBadgeText({ text: '' });
  }
  await chrome.storage.session.remove(OK_SHOWN_AT).catch(() => {});
}

// The worker can stop before the 4 s timer fires, so the time is also kept in
// session storage and checked whenever the worker starts or an event arrives.
async function clearStaleOkBadge() {
  const stored = await chrome.storage.session.get(OK_SHOWN_AT).catch(() => ({}));
  const shownAt = stored?.[OK_SHOWN_AT];
  if (typeof shownAt === 'number' && Date.now() - shownAt >= BADGE_MS) await clearOkBadge();
}

async function flashOk() {
  await chrome.storage.local.remove('lastError').catch(() => {});
  await chrome.action.setBadgeBackgroundColor({ color: OK });
  await chrome.action.setBadgeText({ text: 'OK' });
  await chrome.storage.session.set({ [OK_SHOWN_AT]: Date.now() }).catch(() => {});
  setTimeout(() => void clearOkBadge(), BADGE_MS);
}

// rustdm could not take it, so the browser's own download goes ahead.
async function fallbackToBrowser(url) {
  try {
    await chrome.downloads.download({ url });
  } catch (error) {
    await showFailure({ kind: 'browser_download_failed', message: String(error?.message ?? error) });
  }
}

async function showFailure(error) {
  const lastError = { kind: error.kind, message: describeError(error), at: Date.now() };
  await chrome.storage.local.set({ lastError }).catch(() => {});
  await chrome.action.setBadgeBackgroundColor({ color: RED });
  await chrome.action.setBadgeText({ text: '!' });
}

async function collectCookies(urls) {
  const unique = [...new Set(urls.filter(isWebUrl))];
  const lists = await Promise.all(
    unique.map((url) => chrome.cookies.getAll({ url }).catch(() => [])),
  );
  return dedupeCookies(lists.flat());
}

function messageId() {
  return nextMessageId++;
}

const handedOff = (reply) => reply.ok || reply.error?.kind === 'duplicate';

// Parts opened as tabs (N1f B): which tab shows which part page, in
// session storage. Changes go one after another so two catches at once
// don't overwrite each other.
const PART_TABS = 'partTabs';
let partsTurn = Promise.resolve();
function inPartsTurn(work) {
  const result = partsTurn.then(work, work);
  partsTurn = result.catch(() => {});
  return result;
}

async function partRecords() {
  const stored = await chrome.storage.session.get({ [PART_TABS]: [] }).catch(() => ({}));
  return Array.isArray(stored[PART_TABS]) ? stored[PART_TABS] : [];
}

async function savePartRecords(records) {
  await chrome.storage.session.set({ [PART_TABS]: records }).catch(() => {});
}

// Open the next part pages of `list` as tabs, a few at a time. The first tab
// comes to the front when none of the list's tabs is open.
function openParts(list) {
  return inPartsTurn(async () => {
    const records = await partRecords();
    const want = wantFor(records, list);
    if (want === 0) return { ok: true, opened: 0 };
    const reply = await request({ type: 'parts_next', id: messageId(), list, want }, { send });
    if (!reply.ok) return reply;
    const pages = Array.isArray(reply.result?.pages) ? reply.result.pages : [];
    let next = records;
    const noneOpen = !records.some((r) => r.list === list);
    for (const [i, page] of pages.entries()) {
      const tab = await chrome.tabs.create({ url: page, active: noneOpen && i === 0 });
      next = withRecord(next, { tabId: tab.id, list, page: pageKey(page) });
    }
    await savePartRecords(next);
    return { ok: true, opened: pages.length };
  });
}

// The part tab a download came from, if any.
async function partFor(item) {
  const [active] = await chrome.tabs.query({ active: true, lastFocusedWindow: true }).catch(() => []);
  return recordFor(await partRecords(), item.referrer, active?.id);
}

// A part was caught: close its tab and open the next page of its list.
async function partCaught(part) {
  await inPartsTurn(async () => {
    await savePartRecords(withoutTab(await partRecords(), part.tabId));
  });
  await chrome.tabs.remove(part.tabId).catch(() => {});
  await openParts(part.list);
}

chrome.tabs.onRemoved.addListener((tabId) => {
  void inPartsTurn(async () => savePartRecords(withoutTab(await partRecords(), tabId)));
});

chrome.runtime.onMessage.addListener((message, sender, respond) => {
  if (message?.type !== 'open_parts' || sender?.id !== chrome.runtime.id) return false;
  if (typeof message.list !== 'string') return false;
  const opening = openParts(message.list);
  void whileHanding(opening).catch(() => {});
  opening.then(respond, (error) =>
    respond({ ok: false, error: { kind: 'internal', message: String(error?.message ?? error) } }),
  );
  return true;
});

// Hold the download (the browser keeps writing it) until rustdm has it or fails.
async function handleDownload(item, suggest) {
  let suggested = false;
  const release = () => {
    if (suggested) return;
    suggested = true;
    suggest();
    // Read it so the browser does not log "Unchecked runtime.lastError" when
    // the download is already gone.
    void chrome.runtime.lastError;
  };
  try {
    await clearStaleOkBadge();
    const decision = shouldTakeOver(item, await loadSettings(), recentPosts, Date.now());
    if (!decision.take) return;

    const cookies = await collectCookies([item.url, item.finalUrl]);
    const part = await partFor(item);
    const message = buildDownloadMessage({
      id: messageId(),
      item,
      cookies,
      userAgent: navigator.userAgent,
    });
    if (part) message.parts_page = part.page;
    const reply = await request(message, { send });
    if (!handedOff(reply)) {
      await showFailure(reply.error);
      return;
    }
    try {
      await chrome.downloads.cancel(item.id);
    } catch (error) {
      // The browser still has its copy and keeps it (released below), so say
      // that rustdm has one too instead of claiming success.
      await showFailure({ kind: 'cancel_failed', message: String(error?.message ?? error) });
      return;
    }
    release(); // after cancel, so the browser does not start writing the file
    await chrome.downloads.erase({ id: item.id }).catch(() => {});
    await flashOk();
    if (part && reply.ok) await partCaught(part);
  } catch (error) {
    await showFailure({ kind: 'internal', message: String(error?.message ?? error) }).catch(() => {});
  } finally {
    release();
  }
}

chrome.downloads.onDeterminingFilename.addListener((item, suggest) => {
  void whileHanding(handleDownload(item, suggest));
  return true; // suggest() is called later, once the decision is made
});

async function handleMenuClick(info) {
  await clearStaleOkBadge();
  const url = info.linkUrl || info.srcUrl;
  if (!url) return;
  if (!isWebUrl(url)) {
    await fallbackToBrowser(url); // blob:, data: and the like stay with the browser
    return;
  }
  const refused = offReason(url);
  if (refused) {
    await showFailure({ kind: 'site_off', message: refused });
    return;
  }
  const { granted } = await loadSettings();
  const cookies = granted ? await collectCookies([url]) : [];
  const message = buildMenuMessage({
    id: messageId(),
    url,
    pageUrl: info.pageUrl,
    cookies,
    userAgent: navigator.userAgent,
  });
  const reply = await request(message, { send });
  if (handedOff(reply)) {
    await flashOk();
    return;
  }
  await showFailure(reply.error);
  await fallbackToBrowser(url); // not caught again: it is started by an extension
}

const isBlobMedia = (info) =>
  !info.linkUrl && (info.mediaType === 'video' || info.mediaType === 'audio') && String(info.srcUrl ?? '').startsWith('blob:');

chrome.contextMenus.onClicked.addListener((info, tab) => {
  // The manifest keeps the extension out of private windows ("not_allowed");
  // this is the second lock, in case that ever changes.
  if (tab?.incognito) return;
  if (info.menuItemId === PAGE_MENU_ID) void whileHanding(video.menuPage(info, tab));
  else if (info.menuItemId !== MENU_ID) return;
  else if (isBlobMedia(info)) void whileHanding(video.menuBlob(info, tab));
  else void whileHanding(handleMenuClick(info));
});

// Learn which pages were POSTed, so a form download is left to the browser.
function onBeforeRequest(details) {
  if (details.method === 'POST') recordPost(recentPosts, details.url, Date.now());
}

// Only with the all-sites grant: without it Chrome warns that the extension
// asked for requests it may not see. Called again on the grant.
async function watchPosts() {
  if (!(await chrome.permissions.contains(ALL_URLS).catch(() => false))) return;
  try {
    if (!chrome.webRequest.onBeforeRequest.hasListener(onBeforeRequest)) {
      chrome.webRequest.onBeforeRequest.addListener(onBeforeRequest, {
        urls: ['<all_urls>'],
        types: ['main_frame', 'sub_frame'],
      });
    }
  } catch {
    // No host permission yet; tried again when it is granted.
  }
}

void watchPosts();
const video = installVideo({ chrome, setInterval, clearInterval, now: Date.now, collectCookies, flashOk, showFailure });
void clearStaleOkBadge(); // the worker may have stopped before the 4 s timer fired
chrome.permissions.onAdded.addListener(() => void watchPosts());

// Let rustdm know this browser has the extension: its dashboard shows which
// browsers are connected, and waits for this while one is being added. With
// rustdm missing nobody needs to hear; the panel says it when it is opened.
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const hello = createHello({
  ping: () => request({ type: 'ping', id: messageId() }, { send }),
  local: chrome.storage.local,
  session: chrome.storage.session,
  now: Date.now,
  wait: sleep,
  busy: () => handing > 0 || video.busy(),
  reload: () => chrome.runtime.reload(),
});
const quietly = (work) => void work.catch(() => {});
chrome.runtime.onStartup.addListener(() => quietly(hello.started()));
setTimeout(() => quietly(hello.due()), HELLO_AFTER_MS);

chrome.runtime.onInstalled.addListener((details) => {
  quietly(hello.loaded());
  chrome.contextMenus.create({
    id: MENU_ID,
    title: 'Download with rustdm',
    contexts: ['link', 'video', 'audio'],
  });
  chrome.contextMenus.create({
    id: PAGE_MENU_ID,
    title: 'Download video on this page with rustdm',
    contexts: ['page', 'frame'],
  });
  void video.syncPageMenu();
  if (details.reason === 'install') chrome.runtime.openOptionsPage();
});
