// What the video button needs to know about YouTube: which video its player
// plays, and which of its pages are lists. The Chrome Web Store's version has
// another file in this one's place (packaging/chrome-store/site-video.js).

const VIDEO_ID = /^[A-Za-z0-9_-]{11}$/;
const VIDEO_PATH = /^\/(?:watch|shorts\/|embed\/|live\/|v\/)/;

/** Page scripts the video button needs besides its own. */
export const PAGE_SCRIPTS = ['content/preview-link.js'];
/** Pages the video button stays away from. */
export const OFF_PAGES = [];

/** Why this version takes no video from `address`, or null when it does. */
export const offReason = () => null;

/** True for a page whose player can say which video it plays. */
export function hasPlayer(address) {
  try {
    return /(^|\.)(youtube\.com|youtube-nocookie\.com)$/.test(new URL(address).hostname);
  } catch {
    return false;
  }
}

/** Whether a page lists videos, or undefined when this file doesn't know the site. */
export const listsVideos = (url) => (hasPlayer(url.href) ? !VIDEO_PATH.test(url.pathname) : undefined);

/** The page of the video a player named, or null. */
export const videoPageOf = (playerId) =>
  VIDEO_ID.test(playerId ?? '') ? `https://www.youtube.com/watch?v=${playerId}` : null;

// Runs in the page's own world (its player's API lives there): the id of the
// video the player under the point (x, y) plays, or "".
export function playerVideoAt(x, y) {
  let found = null;
  for (const video of document.querySelectorAll('video')) {
    const box = video.getBoundingClientRect();
    const hit = box.width > 0 && box.height > 0 && x >= box.left && x <= box.right && y >= box.top && y <= box.bottom;
    if (hit && (!found || box.width * box.height < found.area)) found = { video, area: box.width * box.height };
  }
  try {
    return String(found?.video.closest('.html5-video-player')?.getVideoData?.().video_id ?? '');
  } catch {
    return '';
  }
}
