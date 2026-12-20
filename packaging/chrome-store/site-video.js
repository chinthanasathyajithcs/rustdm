// The Chrome Web Store's version of lib/site-video.js. The store's rules don't
// allow downloading from YouTube, so this version leaves YouTube alone: no
// button there, and its links and streams are refused.

const OFF_HOSTS = ['youtube.com', 'youtube-nocookie.com', 'youtu.be', 'googlevideo.com'];
const OFF_MESSAGE = 'This version of the extension does not download from YouTube.';

export const PAGE_SCRIPTS = [];
export const OFF_PAGES = ['*://*.youtube.com/*', '*://*.youtube-nocookie.com/*', '*://youtu.be/*'];

/** Why this version takes no video from `address`, or null when it does. */
export function offReason(address) {
  let host;
  try {
    host = new URL(address).hostname.replace(/\.$/, '');
  } catch {
    return null;
  }
  return OFF_HOSTS.some((off) => host === off || host.endsWith(`.${off}`)) ? OFF_MESSAGE : null;
}

export const hasPlayer = () => false;
export const listsVideos = () => undefined;
export const videoPageOf = () => null;
export const playerVideoAt = () => '';
