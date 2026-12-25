// The Chrome Web Store's version (packaging/chrome-store/pack.mjs): the same
// extension without its YouTube part, which the store's rules don't allow.
import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import test, { after } from 'node:test';
import { pathToFileURL } from 'node:url';
import vm from 'node:vm';
import { inflateRawSync } from 'node:zlib';
import { storeFiles, zip } from '../../packaging/chrome-store/pack.mjs';
import { event, fakePort, makeChrome, settle } from './fake-chrome.js';

const WATCH = 'https://www.youtube.com/watch?v=abcdefghijk';
const REFUSED = /does not download from YouTube/;

const files = storeFiles();
const folder = mkdtempSync(join(tmpdir(), 'rustdm-store-'));
after(() => rmSync(folder, { recursive: true, force: true }));
for (const [path, bytes] of files) {
  mkdirSync(dirname(join(folder, path)), { recursive: true });
  writeFileSync(join(folder, path), bytes);
}
writeFileSync(join(folder, 'package.json'), '{"type":"module"}');
const packed = (path) => import(pathToFileURL(join(folder, path)).href);
const text = (path) => files.get(path).toString('utf8');
const manifest = JSON.parse(text('manifest.json'));

async function installStore(options) {
  const chrome = makeChrome(options);
  const { installVideo } = await packed('video.js');
  const video = installVideo({
    chrome,
    setInterval: () => 1,
    clearInterval: () => {},
    now: () => 1_000_000,
    collectCookies: async () => [],
    feedback: {
      taken: async (note) => chrome.state.log.push(['taken', note]),
      failed: async (error) => chrome.state.log.push(['failure', error]),
      count: async () => chrome.state.log.push(['count']),
    },
  });
  await settle();
  return { chrome, video };
}

const sentAnything = (chrome) =>
  chrome.state.nativePorts.length > 0 || chrome.state.log.some(([kind]) => kind === 'native' || kind === 'executeScript');
const tabAt = (url) => ({ id: 7, url, title: 'A page', incognito: false });

async function openCard(chrome, { url, tabUrl = url, frameId = 0, currentSrc = 'blob:x' }) {
  const port = fakePort({ name: 'rdm-card', sender: { id: chrome.runtime.id, url, frameId, tab: tabAt(tabUrl) } });
  chrome.runtime.onConnect.fire(port);
  port.deliver({ type: 'open', currentSrc, at: { x: 1, y: 1 }, videos: 1 });
  await settle();
  return port;
}

test('the store signs with its own key, so ours is left out and nothing else changes', () => {
  const { key, ...ours } = JSON.parse(readFileSync(new URL('../manifest.json', import.meta.url), 'utf8'));
  assert.ok(key);
  assert.deepEqual(manifest, ours);
});

test('only what the extension runs is packed', () => {
  const paths = [...files.keys()];
  for (const path of ['background.js', 'video.js', 'panel.html', 'panel.js', 'icons/icon128.png', 'lib/native.js', 'content/hover.js']) {
    assert.ok(paths.includes(path), path);
  }
  assert.deepEqual(paths.filter((p) => /^test\/|package|node_modules|\.map$|\.mjs$/.test(p)), []);
});

test('every module a packed file imports is packed', () => {
  for (const path of files.keys()) {
    if (!path.endsWith('.js')) continue;
    for (const [, name] of text(path).matchAll(/from '(\.[^']+)'/g)) {
      const target = join(dirname(path), name).replaceAll('\\', '/');
      assert.ok(files.has(target), `${path} imports ${target}`);
    }
  }
});

test('YouTube is named only where it is refused', () => {
  const naming = [...files.keys()].filter((path) => /\.(js|html|json)$/.test(path) && /youtu/i.test(text(path)));
  assert.deepEqual(naming, ['lib/site-video.js']);
  assert.equal(files.has('content/preview-link.js'), false);
});

test('the video button is registered for other sites and never on YouTube', async () => {
  const { chrome } = await installStore();
  const [script] = chrome.state.registered;
  assert.deepEqual(script.matches, ['<all_urls>']);
  assert.deepEqual(script.excludeMatches, ['*://*.youtube.com/*', '*://*.youtube-nocookie.com/*', '*://youtu.be/*']);
  for (const path of script.js) assert.ok(files.has(path), path);
});

test('"Download video on this page" refuses YouTube and says so', async () => {
  for (const url of [WATCH, 'https://m.youtube.com/shorts/abcdefghijk', 'https://music.youtube.com/watch?v=abcdefghijk']) {
    const { chrome, video } = await installStore();
    await video.menuPage({ pageUrl: url }, tabAt(url));
    assert.equal(sentAnything(chrome), false, url);
    assert.match(chrome.state.log.find(([kind]) => kind === 'failure')[1].message, REFUSED);
  }
});

test('"Download with rustdm" on a YouTube link refuses it and starts nothing', async () => {
  const chrome = makeChrome();
  const started = [];
  chrome.state.badge = '';
  chrome.downloads = { onDeterminingFilename: event(), download: async (o) => started.push(o.url) };
  chrome.action = { setBadgeText: async () => {}, setBadgeBackgroundColor: async () => {}, getBadgeText: async () => '' };
  chrome.runtime.onInstalled = event();
  chrome.runtime.onStartup = event();
  globalThis.chrome = chrome;
  await packed('background.js');
  chrome.contextMenus.onClicked.fire({ menuItemId: 'rustdm-download-link', linkUrl: WATCH, pageUrl: 'https://blog.example.com/' }, tabAt('https://blog.example.com/'));
  await settle();
  assert.equal(sentAnything(chrome), false);
  assert.deepEqual(started, []);
  assert.match(chrome.storage.local.data.lastError.message, REFUSED);
  chrome.contextMenus.onClicked.fire({ menuItemId: 'rustdm-download-link', linkUrl: 'https://example.com/a.zip', pageUrl: WATCH }, tabAt(WATCH));
  await settle();
  assert.equal(chrome.state.log.find(([kind]) => kind === 'native')[1].url, 'https://example.com/a.zip');
});

test('a YouTube player inside another page is refused too', async () => {
  const { chrome, video } = await installStore();
  const embed = 'https://www.youtube-nocookie.com/embed/abcdefghijk';
  await video.menuPage({ pageUrl: 'https://blog.example.com/', frameUrl: embed, frameId: 4 }, tabAt('https://blog.example.com/'));
  assert.equal(sentAnything(chrome), false);
});

test('a card opened on YouTube asks rustdm for nothing', async () => {
  const { chrome } = await installStore();
  const card = await openCard(chrome, { url: WATCH });
  assert.equal(sentAnything(chrome), false);
  assert.match(card.posted.at(-1).view.message, REFUSED);
});

test('a stream from YouTube is never caught for a page to offer', async () => {
  const { chrome, video } = await installStore();
  chrome.webRequest.onHeadersReceived.fire({
    url: 'https://rr1---sn-abc.googlevideo.com/videoplayback?id=1',
    type: 'media',
    statusCode: 200,
    tabId: 7,
    frameId: 4,
    responseHeaders: [
      { name: 'content-type', value: 'video/mp4' },
      { name: 'content-length', value: '50000000' },
    ],
  });
  await settle();
  assert.deepEqual(await video.caughtFor(7), []);
});

test('videos on other sites work as in the full version', async () => {
  const { chrome, video } = await installStore();
  await video.menuPage({ pageUrl: 'https://video.example.com/watch/1' }, tabAt('https://video.example.com/watch/1'));
  const sent = chrome.state.log.find(([kind]) => kind === 'native')[1];
  assert.equal(sent.url, 'https://video.example.com/watch/1');
  assert.equal(sent.page, undefined);
});

test('an address that only looks like YouTube is not refused', async () => {
  const { offReason } = await packed('lib/site-video.js');
  for (const url of ['https://notyoutube.com/watch?v=1', 'https://youtube.com.example.com/', 'not a link', undefined]) {
    assert.equal(offReason(url), null, String(url));
  }
  for (const url of [WATCH, 'https://youtu.be/abcdefghijk', 'https://WWW.YouTube.com./watch?v=1']) {
    assert.match(offReason(url), REFUSED, url);
  }
});

test('the page script finds no YouTube link in the store version', () => {
  const context = { WeakMap, Set, URL };
  vm.runInNewContext(text('content/hover-logic.js'), context);
  const link = { getAttribute: () => '/watch?v=abcdefghijk' };
  const parent = { querySelectorAll: () => [link], parentElement: null };
  const video = { closest: () => null, parentElement: parent };
  assert.equal(context.rdmHover.videoLink(video, 'https://www.youtube.com/'), null);
});

// Read back without a library: each entry's local header, then its bytes.
function unzip(bytes) {
  const found = new Map();
  let at = 0;
  while (bytes.readUInt32LE(at) === 0x04034b50) {
    const size = bytes.readUInt32LE(at + 18);
    const nameLength = bytes.readUInt16LE(at + 26);
    const start = at + 30 + nameLength + bytes.readUInt16LE(at + 28);
    found.set(bytes.toString('utf8', at + 30, at + 30 + nameLength), inflateRawSync(bytes.subarray(start, start + size)));
    at = start + size;
  }
  return found;
}

test('the zip holds every file unchanged, and is the same each time', () => {
  const bytes = zip(files);
  assert.deepEqual([...unzip(bytes)].map(([p, b]) => [p, b.toString('base64')]), [...files].map(([p, b]) => [p, b.toString('base64')]));
  assert.ok(zip(files).equals(bytes));
});

test('the listing gives a reason for every permission', () => {
  const listing = readFileSync(new URL('../../packaging/chrome-store/listing.md', import.meta.url), 'utf8');
  for (const name of manifest.permissions) assert.match(listing, new RegExp(`^\\| \`${name}\` \\| \\S`, 'm'), name);
});
