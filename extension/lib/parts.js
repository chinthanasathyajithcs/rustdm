// Parts opened as tabs (N1f B): rdmd keeps a list of part pages only the
// browser can open; the extension opens a few as tabs, notes which tab shows
// which page, and when a download comes from one of them names that page to
// rustdm, closes the tab and opens the next. Pure helpers; the records live
// in storage.session (a browser restart forgets them; rdmd offers the pages
// again).

/** Part tabs open at once for one list. */
export const PARTS_AT_ONCE = 3;

/** A page without what follows its `#`, as browsers send it as a Referer. */
export function pageKey(url) {
  try {
    const parsed = new URL(url);
    parsed.hash = '';
    return parsed.href;
  } catch {
    return '';
  }
}

/** How many more tabs to open for `list`. */
export function wantFor(records, list) {
  const open = records.filter((r) => r.list === list).length;
  return Math.max(0, PARTS_AT_ONCE - open);
}

/**
 * The part tab a download came from: the one showing the page the browser
 * names as its Referer, else the active tab when it is a part tab (a site
 * that sends no Referer). Null for any other download.
 */
export function recordFor(records, referrer, activeTabId) {
  const key = referrer ? pageKey(referrer) : '';
  return (
    (key && records.find((r) => r.page === key)) ||
    records.find((r) => r.tabId === activeTabId) ||
    null
  );
}

export const withRecord = (records, record) => [...records.filter((r) => r.tabId !== record.tabId), record];
export const withoutTab = (records, tabId) => records.filter((r) => r.tabId !== tabId);

/** "23 of 76 caught" */
export function partsLine(list) {
  return `${list.caught} of ${list.total} caught`;
}
