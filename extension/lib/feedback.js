// What the user sees after a download is caught: a short note on the page,
// and on the toolbar button how many of this browser's downloads are running.
// `chrome` and the timers are passed in so tests can use fakes.

import { describeError } from './native.js';

export const COUNT_EVERY_MS = 3000;
/** How long the count goes on while downloads only wait for the user. */
export const USER_WAIT_MS = 10 * 60_000;
/** A link's own blank tab may be in front for a moment: then try once more. */
export const NOTE_AGAIN_MS = 600;
/** The host lists at most this many. */
const MOST_LISTED = 20;
export const OK = '#4d4d4d';
export const RED = '#cf222e';
const PROBLEM = '!';
const NOTE_FILES = ['content/metal.css.js', 'content/note.js'];
const RUNNING = new Set(['active', 'queued', 'retrying', 'pausing']);
const WAITING = new Set(['waiting', 'choosing']);

/** How many of `downloads` run, and how many wait for the user. */
export function tally(downloads) {
  const list = Array.isArray(downloads) ? downloads : [];
  return {
    running: list.filter((d) => RUNNING.has(d?.status)).length,
    waiting: list.filter((d) => WAITING.has(d?.status)).length,
  };
}

/** The note for rustdm's answer to a download it has. `asks` is for a video page. */
export function takenNote(reply, { name = '', asks = false } = {}) {
  const file = String(reply?.result?.filename || name);
  if (!reply?.ok) return { title: 'Already in rustdm', file, line: '' };
  if (reply.result?.choose_folder) return { title: 'Sent to rustdm', file, line: 'Pick where to save it in the rustdm window.' };
  if (asks) return { title: 'Sent to rustdm', file, line: 'If it has several qualities, pick one in rustdm.' };
  return { title: 'Downloading in rustdm', file, line: '' };
}

/**
 * @param deps `{chrome, openSession, now, wait}`; `openSession()` gives one
 * conversation with the host, as in lib/native.js.
 */
export function createFeedback({ chrome, openSession, now, wait }) {
  let counting = false;
  let again = false;
  let waitUntil = 0;

  async function clearProblem() {
    if ((await chrome.action.getBadgeText({})) === PROBLEM) await chrome.action.setBadgeText({ text: '' });
  }

  // A problem stays on the button until the user has seen it in the panel.
  async function showCount(running) {
    await chrome.action.setTitle({ title: running > 0 ? `rustdm: ${running} downloading` : 'rustdm' });
    if ((await chrome.action.getBadgeText({})) === PROBLEM) return;
    const text = running >= MOST_LISTED ? `${MOST_LISTED}+` : String(running);
    await chrome.action.setBadgeBackgroundColor({ color: OK });
    await chrome.action.setBadgeText({ text: running > 0 ? text : '' });
  }

  /** Keep the number on the button right until nothing runs. */
  async function count() {
    again = true; // a download added during the last look is looked for too
    if (counting) return;
    counting = true;
    const session = openSession();
    try {
      for (;;) {
        again = false;
        const reply = await session.request({ type: 'list' });
        const { running, waiting } = tally(reply.ok ? reply.result?.downloads : []);
        await showCount(running);
        const wanted = running > 0 || (waiting > 0 && now() < waitUntil) || again;
        if (!reply.ok || !wanted) return;
        await wait(COUNT_EVERY_MS);
      }
    } finally {
      counting = false;
      session.close();
    }
  }

  async function activeTab() {
    const [tab] = await chrome.tabs.query({ active: true, lastFocusedWindow: true });
    return tab;
  }

  // Some pages take no note (the browser's own, or all of them before "Allow
  // on all sites"); the button still shows the count there.
  async function showNote(note) {
    for (const delay of [0, NOTE_AGAIN_MS]) {
      if (delay > 0) await wait(delay);
      try {
        const tab = await activeTab();
        if (!tab || tab.incognito) continue;
        const target = { tabId: tab.id };
        await chrome.scripting.executeScript({ target, files: NOTE_FILES });
        await chrome.scripting.executeScript({ target, func: (shown) => globalThis.rdmNote?.show(shown), args: [note] });
        return;
      } catch {
        // Tried once more, then left at that.
      }
    }
  }

  /** rustdm has the download. With no `note` only the button tells. */
  async function taken(note) {
    await chrome.storage.local.remove('lastError').catch(() => {});
    await clearProblem();
    waitUntil = now() + USER_WAIT_MS;
    void count().catch(() => {});
    if (note) void showNote(note);
  }

  /** rustdm did not take it, or something went wrong after that. */
  async function failed(error) {
    const message = describeError(error);
    await chrome.storage.local.set({ lastError: { kind: error?.kind, message, at: now() } }).catch(() => {});
    await chrome.action.setBadgeBackgroundColor({ color: RED });
    await chrome.action.setBadgeText({ text: PROBLEM });
    const title = error?.kind === 'cancel_failed' ? 'rustdm has it, but so does the browser' : "rustdm didn't take this download";
    void showNote({ title, file: '', line: message, problem: true });
  }

  return { taken, failed, count };
}
