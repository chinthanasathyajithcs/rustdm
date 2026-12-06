// Where and when the "Download this video" bar and its card show (spec 8.2,
// 9.1). Pure functions on globalThis.rdmHover: content scripts are classic
// scripts, and the tests run this file in a fresh `vm` context.
'use strict';

(() => {
  const MIN_HOVER = Object.freeze({ width: 200, height: 112 });
  const MIN_PLAY = Object.freeze({ width: 320, height: 180 });
  const HIDE_AFTER_MS = 1500;
  const PLAY_SHOW_MS = 4000;
  // The pointer stays this long on a video before its bar shows: a pass over a
  // page's previews shows nothing.
  const HOVER_DELAY_MS = 150;
  // The pointer rests this long before the video is looked up ahead of the
  // click (spec 1f): on the video, or on the bar itself.
  const LOOKUP_REST_MS = 600;
  const BAR_LOOKUP_REST_MS = 200;
  const BAR_TEXT = 'Download this video';
  const RETRY_FAILED_MS = 60_000;
  // Sites where the bar is off; the oldest goes once there are more.
  const MAX_OFF_SITES = 200;
  const INSET_PX = 8;
  const GAP_PX = 4;
  const FOUR_K_HEIGHT = 2160;
  const UNITS = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];

  const atLeast = (rect, min) => rect.width >= min.width && rect.height >= min.height;
  const clamp = (value, low, high) => Math.max(low, Math.min(value, Math.max(low, high)));

  function containsPoint(rect, x, y) {
    return x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom;
  }

  /**
   * `candidates` come topmost first: `[{video, rect, visible}]`. `visible` may
   * be a function, asked only of a video big enough and under the pointer.
   */
  function pickHovered(candidates, x, y) {
    const shown = (c) => (typeof c.visible === 'function' ? c.visible() : c.visible);
    return candidates.find((c) => atLeast(c.rect, MIN_HOVER) && containsPoint(c.rect, x, y) && shown(c)) ?? null;
  }

  /** Inside the video's top-right corner, INSET_PX in; kept on the screen. */
  function barPlacement(videoRect, viewport, barSize) {
    return {
      left: clamp(videoRect.right - barSize.width - INSET_PX, 0, viewport.width - barSize.width),
      top: clamp(videoRect.top + INSET_PX, 0, viewport.height - barSize.height),
    };
  }

  /** Below the bar, or above it when it does not fit; right edges lined up. */
  function cardPlacement(barRect, viewport, cardSize) {
    const below = barRect.bottom + GAP_PX;
    const top = below + cardSize.height <= viewport.height ? below : barRect.top - cardSize.height - GAP_PX;
    return {
      left: clamp(barRect.right - cardSize.width, 0, viewport.width - cardSize.width),
      top: clamp(top, 0, viewport.height - cardSize.height),
    };
  }

  function shouldShowOnPlay({ muted, volume, rect, visible }) {
    return !muted && volume > 0 && Boolean(visible) && atLeast(rect, MIN_PLAY);
  }

  /** `rect` grown by `px` on every side. */
  function inflate(rect, px) {
    const left = rect.left - px;
    const top = rect.top - px;
    const right = rect.right + px;
    const bottom = rect.bottom + px;
    return { left, top, right, bottom, width: right - left, height: bottom - top };
  }

  function createBar() {
    return { video: null, mode: null, hideAt: null, cardOpen: false, pending: null };
  }

  const hidden = (bar) => ({ ...bar, video: null, mode: null, hideAt: null, pending: null });

  /**
   * One event in, the next bar out. `memory` holds two WeakSets kept for the
   * page's life: `dismissed` (✕ pressed) and `played` (shown on first play).
   */
  function barStep(bar, event, memory) {
    switch (event.type) {
      case 'hover': {
        if (memory.dismissed.has(event.video)) return bar.video === event.video ? hidden(bar) : bar;
        // An open card keeps the bar on its own video.
        if (bar.cardOpen && bar.video !== event.video) return bar.pending ? { ...bar, pending: null } : bar;
        if (bar.video === event.video) return { ...bar, mode: 'hover', hideAt: null, pending: null };
        const since = bar.pending?.video === event.video ? bar.pending.since : event.now;
        if (event.now - since < HOVER_DELAY_MS) return { ...bar, pending: { video: event.video, since } };
        return { ...bar, video: event.video, mode: 'hover', hideAt: null, pending: null };
      }
      case 'away': {
        const calm = { ...bar, pending: null };
        if (!bar.video || bar.mode !== 'hover' || bar.hideAt !== null) return bar.pending ? calm : bar;
        return { ...calm, hideAt: event.now + HIDE_AFTER_MS };
      }
      case 'played':
        if (memory.dismissed.has(event.video) || memory.played.has(event.video)) return bar;
        memory.played.add(event.video);
        return { ...bar, video: event.video, mode: 'play', hideAt: event.now + PLAY_SHOW_MS };
      case 'tick':
        if (!bar.video || bar.cardOpen || bar.hideAt === null || event.now < bar.hideAt) return bar;
        return hidden(bar);
      case 'dismiss':
        memory.dismissed.add(event.video);
        return bar.video === event.video ? hidden(bar) : bar;
      case 'gone':
        return bar.video === event.video ? hidden(bar) : bar;
      case 'card':
        if (event.open) return { ...bar, cardOpen: true, hideAt: null };
        return { ...bar, cardOpen: false, hideAt: bar.video ? event.now + HIDE_AFTER_MS : null };
      default:
        return bar;
    }
  }

  /** Where the shadow host lives in fullscreen: not inside a bare <video>. */
  function fullscreenParent(fullscreenElement, root) {
    return fullscreenElement && fullscreenElement.tagName !== 'VIDEO' ? fullscreenElement : root;
  }

  const YOUTUBE_ID = /^[A-Za-z0-9_-]{11}$/;
  const LINK_WALK = 12;

  function youtubeIdOf(url) {
    const host = url.hostname.replace(/^(www|m|music)\./, '');
    if (host === 'youtu.be') return url.pathname.split('/')[1];
    if (host !== 'youtube.com') return null;
    if (url.pathname === '/watch') return url.searchParams.get('v');
    const [, kind, id] = url.pathname.split('/');
    return kind === 'shorts' ? id : null;
  }

  function webUrl(href, base) {
    try {
      const url = new URL(href, base);
      return url.protocol === 'http:' || url.protocol === 'https:' ? url : null;
    } catch {
      return null;
    }
  }

  /**
   * The video's own page when the page says which one it is, else null:
   * a preview that is itself a link; on YouTube, the nearest box around the
   * video that links to exactly one video (a box naming two names none).
   */
  function videoLink(video, pageUrl) {
    const anchor = video.closest?.('a[href]');
    const own = anchor && webUrl(anchor.getAttribute('href'), pageUrl);
    if (own) return own.href;
    const page = webUrl(pageUrl);
    if (!page || !/(^|\.)youtube\.com$/.test(page.hostname)) return null;
    let node = video.parentElement;
    for (let i = 0; node && i < LINK_WALK; i += 1, node = node.parentElement) {
      const ids = new Set();
      for (const link of node.querySelectorAll?.('a[href]') ?? []) {
        const url = webUrl(link.getAttribute('href'), pageUrl);
        const id = url && youtubeIdOf(url);
        if (id && YOUTUBE_ID.test(id)) ids.add(id);
      }
      if (ids.size === 1) return `https://www.youtube.com/watch?v=${[...ids][0]}`;
      if (ids.size > 1) return null;
    }
    return null;
  }

  /** The dashboard's format_bytes: binary units, one decimal. */
  function formatBytes(bytes) {
    let value = bytes;
    let unit = 0;
    while (value >= 1024 && unit < UNITS.length - 1) {
      value /= 1024;
      unit += 1;
    }
    return unit === 0 ? `${bytes} B` : `${value.toFixed(1)} ${UNITS[unit]}`;
  }

  /** True once the pointer has rested long enough and nothing was asked yet. */
  function lookupDue({ restingSince, onBar, now, entry }) {
    if (typeof restingSince !== 'number') return false;
    if (now - restingSince < (onBar ? BAR_LOOKUP_REST_MS : LOOKUP_REST_MS)) return false;
    if (!entry) return true;
    // Stopped by a newer lookup: again on a new rest, never in a loop.
    if (typeof entry.stoppedAt === 'number') return restingSince > entry.stoppedAt;
    if (typeof entry.failedAt === 'number') return now - entry.failedAt >= RETRY_FAILED_MS;
    return false; // asked, or answered
  }

  /**
   * A video's entry after its peek replied: the answer, a lookup stopped by a
   * newer one (`{stopped: true}`), or nothing found (failed).
   */
  function entryAfterPeek(page, reply, now) {
    if (Array.isArray(reply?.choices) && reply.choices.length > 0) return { page, found: reply };
    if (reply?.stopped === true) return { page, found: null, stoppedAt: now };
    return { page, found: null, failedAt: now };
  }

  /**
   * A video's lookup entry `{page, found}` while the page address is still
   * `page`, else null: YouTube keeps one <video> as it moves between videos.
   */
  function answerOn(entry, page) {
    return entry && entry.page === page ? entry : null;
  }

  /** The bar's text: the quality a click downloads, once it is known. */
  function barLabel(answer) {
    const choice = answer?.choices?.[answer.default];
    if (!choice?.label) return BAR_TEXT;
    const bytes = typeof choice.size_bytes === 'number' ? choice.size_bytes : null;
    const size = bytes === null ? '' : ` · ${choice.size_is_estimate ? '~' : ''}${formatBytes(bytes)}`;
    return `Download ${choice.label}${size}`;
  }

  /** A site as the bar's "Hide on" names it: the host name without `www.`. */
  function siteOf(hostname) {
    return String(hostname ?? '').toLowerCase().replace(/^www\./, '');
  }

  /** `sites` with `site` turned off: listed once, newest last, at most MAX_OFF_SITES. */
  function withSiteOff(sites, site) {
    if (!site) return [...sites];
    return [...sites.filter((s) => s !== site), site].slice(-MAX_OFF_SITES);
  }

  /** `sites` with `site` turned back on. */
  function withSiteOn(sites, site) {
    return sites.filter((s) => s !== site);
  }

  /** Whether the bar is off on the page at `hostname`. */
  function isSiteOff(sites, hostname) {
    return Array.isArray(sites) && sites.includes(siteOf(hostname));
  }

  /** What a screen reader says for the bar: its text, and who downloads. */
  function barSpoken(answer) {
    return `${barLabel(answer)} with rustdm`;
  }

  /** The dashboard's format_duration: "m:ss", or "h:mm:ss" from an hour. */
  function formatDuration(secs) {
    const two = (n) => String(n).padStart(2, '0');
    const hours = Math.floor(secs / 3600);
    const minutes = Math.floor((secs % 3600) / 60);
    const seconds = Math.floor(secs % 60);
    return hours > 0 ? `${hours}:${two(minutes)}:${two(seconds)}` : `${minutes}:${two(seconds)}`;
  }

  /** A quality row's three columns, as the dashboard's quality dialog shows them. */
  function choiceRow(choice) {
    const bytes = typeof choice.size_bytes === 'number' ? choice.size_bytes : null;
    const size = bytes === null ? '' : `${choice.size_is_estimate ? '~' : ''}${formatBytes(bytes)}`;
    const fourK = typeof choice.height === 'number' && choice.height >= FOUR_K_HEIGHT ? ' (4K)' : '';
    return { label: String(choice.label ?? ''), container: String(choice.container ?? ''), size: `${size}${fourK}`.trim() };
  }

  /**
   * A message split into plain text and commands: `rdm browser install` in
   * backticks becomes a code part. An odd number of backticks leaves the
   * whole message as text; empty parts are dropped.
   */
  function messageParts(text) {
    if (typeof text !== 'string') return [];
    const pieces = text.split('`');
    if (pieces.length % 2 === 0) return text ? [{ text, code: false }] : [];
    return pieces
      .map((piece, i) => ({ text: piece, code: i % 2 === 1 }))
      .filter((part) => part.text !== '');
  }

  globalThis.rdmHover = Object.freeze({
    MIN_HOVER,
    MIN_PLAY,
    HIDE_AFTER_MS,
    PLAY_SHOW_MS,
    INSET_PX,
    GAP_PX,
    HOVER_DELAY_MS,
    LOOKUP_REST_MS,
    BAR_LOOKUP_REST_MS,
    BAR_TEXT,
    RETRY_FAILED_MS,
    MAX_OFF_SITES,
    siteOf,
    messageParts,
    withSiteOff,
    withSiteOn,
    isSiteOff,
    lookupDue,
    entryAfterPeek,
    answerOn,
    barLabel,
    barSpoken,
    containsPoint,
    pickHovered,
    barPlacement,
    inflate,
    cardPlacement,
    shouldShowOnPlay,
    createBar,
    barStep,
    fullscreenParent,
    formatBytes,
    formatDuration,
    choiceRow,
    videoLink,
  });
})();
