// The Chrome Web Store's version (packaging/chrome-store/pack.mjs): the same
// extension, signed by the store instead of by us.
import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import test, { after } from 'node:test';
import { pathToFileURL } from 'node:url';
import vm from 'node:vm';
import { inflateRawSync } from 'node:zlib';
import { storeFiles, zip } from '../../packaging/chrome-store/pack.mjs';
import { makeChrome, settle } from './fake-chrome.js';

const VIDEO_ID = 'abcdefghijk';
const WATCH = `https://www.youtube.com/watch?v=${VIDEO_ID}`;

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

const tabAt = (url) => ({ id: 7, url, title: 'A page', incognito: false });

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

test('every other packed file is the extension\'s own, unchanged', () => {
  for (const [path, bytes] of files) {
    if (path === 'manifest.json') continue;
    assert.ok(bytes.equals(readFileSync(new URL(`../${path}`, import.meta.url))), path);
  }
});

test('the video button is registered for every site, with all its page scripts', async () => {
  const { chrome } = await installStore();
  const [script] = chrome.state.registered;
  assert.deepEqual(script.matches, ['<all_urls>']);
  assert.deepEqual(script.excludeMatches, []);
  assert.ok(script.js.includes('content/preview-link.js'));
  for (const path of script.js) assert.ok(files.has(path), path);
});

test('"Download video on this page" sends a YouTube video as it does any other', async () => {
  for (const url of [WATCH, 'https://video.example.com/watch/1']) {
    const { chrome, video } = await installStore();
    await video.menuPage({ pageUrl: url }, tabAt(url));
    assert.equal(chrome.state.log.find(([kind]) => kind === 'native')[1].url, url);
  }
});

test('the page script reads which video a YouTube preview links to', () => {
  const context = { WeakMap, Set, URL };
  vm.createContext(context);
  for (const path of ['content/hover-logic.js', 'content/preview-link.js']) vm.runInContext(text(path), context);
  const link = { getAttribute: () => `/watch?v=${VIDEO_ID}` };
  const parent = { querySelectorAll: () => [link], parentElement: null };
  const video = { closest: () => null, parentElement: parent };
  assert.equal(context.rdmHover.videoLink(video, 'https://www.youtube.com/'), WATCH);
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
