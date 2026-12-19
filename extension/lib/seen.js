// "Find files on this page" (N1): the open page's links as the browser shows
// them, so rustdm can list files on pages it can't read by itself (a paste
// that is only readable once opened, a page built by scripts, a page behind
// a sign-in). rdmd checks them again and keeps only http and https links.

/** Most links sent; the host refuses more. */
export const MAX_SEEN_LINKS = 1000;
/** Longest link sent; longer ones are no download link. */
const MAX_URL_CHARS = 4096;
/** Enough words to tell "Part 07 (Mirror 2)" from an ad. */
const MAX_TEXT_CHARS = 120;
/** Native messages to the host are at most 1 MiB; stay well under. */
const MAX_SEEN_CHARS = 800_000;

/**
 * Runs inside the page through chrome.scripting, so it uses nothing from
 * this file: every link with its words, as the page shows them now, and
 * whether it stands in the site's menu, header or footer.
 */
export function readLinks() {
  const inMenu = (a) =>
    Boolean(
      a.closest('nav, footer, [role="navigation"], [role="menubar"], [role="menu"], [role="contentinfo"]') ||
        (a.closest('header') && !a.closest('main, article')),
    );
  return {
    title: document.title,
    links: Array.from(document.querySelectorAll('a[href]'), (a) => ({
      url: a.href,
      text: (a.innerText || a.title || '').trim().slice(0, 120),
      menu: inMenu(a),
    })),
  };
}

/**
 * What is sent from what `readLinks` gave: web links once each, short words,
 * within the message limit. A link in a menu and also in the text counts as
 * in the text. Nothing usable gives {}.
 */
export function seenPage(raw) {
  const links = [];
  const kept = new Map();
  let size = 0;
  for (const link of Array.isArray(raw?.links) ? raw.links : []) {
    const url = typeof link?.url === 'string' ? link.url : '';
    if (!/^https?:\/\//i.test(url) || url.length > MAX_URL_CHARS) continue;
    const before = kept.get(url);
    if (before !== undefined && (link.menu || !links[before].menu)) continue;
    const text = typeof link.text === 'string' ? link.text.replace(/\s+/g, ' ').trim().slice(0, MAX_TEXT_CHARS) : '';
    if (before !== undefined) {
      links[before] = { url, text };
      continue;
    }
    size += url.length + text.length + 32;
    if (links.length >= MAX_SEEN_LINKS || size > MAX_SEEN_CHARS) break;
    kept.set(url, links.length);
    links.push(link.menu ? { url, text, menu: true } : { url, text });
  }
  if (links.length === 0) return {};
  const title = typeof raw.title === 'string' ? raw.title.trim().slice(0, 300) : '';
  return title ? { title, links } : { links };
}
