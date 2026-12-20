// On YouTube's lists (home, search, a channel) a preview doesn't say which
// video it is; the box around it links to it. Used by rdmHover.videoLink.
'use strict';

(() => {
  const VIDEO_ID = /^[A-Za-z0-9_-]{11}$/;
  const LINK_WALK = 12;

  function idOf(href, base) {
    let url;
    try {
      url = new URL(href, base);
    } catch {
      return null;
    }
    const host = url.hostname.replace(/^(www|m|music)\./, '');
    if (host === 'youtu.be') return url.pathname.split('/')[1];
    if (host !== 'youtube.com') return null;
    if (url.pathname === '/watch') return url.searchParams.get('v');
    const [, kind, id] = url.pathname.split('/');
    return kind === 'shorts' ? id : null;
  }

  /**
   * The page of the one video the nearest box around `video` links to, or
   * null (a box naming two names none). `page` is the page's URL.
   */
  globalThis.rdmPreviewLink = (video, page) => {
    if (!/(^|\.)youtube\.com$/.test(page.hostname)) return null;
    let node = video.parentElement;
    for (let i = 0; node && i < LINK_WALK; i += 1, node = node.parentElement) {
      const ids = new Set();
      for (const link of node.querySelectorAll?.('a[href]') ?? []) {
        const id = idOf(link.getAttribute('href'), page.href);
        if (id && VIDEO_ID.test(id)) ids.add(id);
      }
      if (ids.size === 1) return `https://www.youtube.com/watch?v=${[...ids][0]}`;
      if (ids.size > 1) return null;
    }
    return null;
  };
})();
