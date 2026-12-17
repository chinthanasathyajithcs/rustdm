// When downloads are caught (N6): not on sites the user turned off, and not
// while catching is paused. Pure: no browser APIs.

/** Most sites kept in the "not caught on" list; the oldest go first. */
export const MAX_OFF_SITES = 200;
/** "Until the browser restarts": session storage is emptied then anyway. */
export const UNTIL_RESTART = Number.MAX_SAFE_INTEGER;
export const PAUSES = { '15m': 15 * 60_000, '1h': 60 * 60_000, restart: null };

/** A site as the panel names it: the host name without `www.`, or '' for none. */
export function siteOf(address) {
  try {
    const { protocol, hostname } = new URL(address);
    if (protocol !== 'http:' && protocol !== 'https:') return '';
    return hostname.toLowerCase().replace(/^www\./, '');
  } catch {
    return '';
  }
}

/** `sites` with `site` turned off: listed once, newest last. */
export function withSiteOff(sites, site) {
  const list = Array.isArray(sites) ? sites : [];
  if (!site) return [...list];
  return [...list.filter((s) => s !== site), site].slice(-MAX_OFF_SITES);
}

/** `sites` with `site` turned back on. */
export function withSiteOn(sites, site) {
  return (Array.isArray(sites) ? sites : []).filter((s) => s !== site);
}

/**
 * Whether a download comes from a site the user turned off: the page it was
 * started from, or the file's own site.
 */
export function fromOffSite(item, offSites) {
  if (!Array.isArray(offSites) || offSites.length === 0) return false;
  const sites = [item.referrer, item.url, item.finalUrl].map(siteOf).filter(Boolean);
  return sites.some((site) => offSites.includes(site));
}

/** When a pause picked in the panel ends (ms), from `now`. */
export function pauseEnd(choice, now) {
  if (!(choice in PAUSES)) throw new Error(`unknown pause ${choice}`);
  const length = PAUSES[choice];
  return length === null ? UNTIL_RESTART : now + length;
}

/** Whether catching is paused at `now`. */
export function isPaused(pausedUntil, now) {
  return typeof pausedUntil === 'number' && now < pausedUntil;
}

/** "Paused until 15:30" or "Paused until the browser restarts". */
export function pausedText(pausedUntil, clock) {
  return pausedUntil >= UNTIL_RESTART
    ? 'Catching is paused until the browser restarts'
    : `Catching is paused until ${clock(pausedUntil)}`;
}

const STATE_WORDS = {
  queued: 'queued',
  pausing: 'pausing',
  paused: 'paused',
  retrying: 'retrying',
  choosing: 'pick a quality in rustdm',
  waiting: 'waiting for you in rustdm',
};

/** "42% · 1.2 MiB/s" while it runs, else its state in words. */
export function downloadLine(d, formatBytes) {
  const percent = typeof d.progress === 'number' ? `${Math.floor(d.progress * 100)}%` : '';
  if (d.status === 'active') {
    const speed = d.speed_bps > 0 ? `${formatBytes(d.speed_bps)}/s` : '';
    return [percent, speed].filter(Boolean).join(' · ') || 'starting';
  }
  return [percent, STATE_WORDS[d.status] ?? d.status].filter(Boolean).join(' · ');
}
