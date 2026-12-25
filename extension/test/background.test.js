// Runs background.js against a fake `chrome` to check the hand-off sequence.
import assert from 'node:assert/strict';
import test from 'node:test';

const listeners = {};
const allListeners = {};
const log = [];
const store = {};
const session = {};
const state = {
  granted: true,
  reply: { id: 1, ok: true, result: { download_id: 'dl_1' } },
  cookies: [],
  cancelFails: false,
  downloadFails: false,
  badge: '',
  activeTab: { id: 5 },
};
// The note put on the page last.
const noteShown = () => log.filter((e) => e[0] === 'script' && !Array.isArray(e[1])).at(-1)?.[1];

const event = (name) => ({
  addListener: (fn) => {
    listeners[name] = fn;
    (allListeners[name] ??= []).push(fn);
  },
  hasListener: (fn) => listeners[name] === fn,
});

globalThis.chrome = {
  downloads: {
    onDeterminingFilename: event('determining'),
    cancel: async (id) => {
      if (state.cancelFails) throw new Error('Invalid download id');
      log.push(['cancel', id]);
    },
    erase: async (q) => log.push(['erase', q.id]),
    download: async (o) => {
      log.push(['download', o.url]);
      if (state.downloadFails) throw new Error('Invalid URL');
    },
  },
  contextMenus: { onClicked: event('menu'), create: (o) => log.push(['menu', o.id]), update: async () => {} },
  runtime: {
    onInstalled: event('installed'),
    onStartup: event('startup'),
    onConnect: event('connect'),
    onMessage: event('message'),
    openOptionsPage: () => log.push(['options']),
    sendNativeMessage: async (host, message) => {
      log.push(['native', message.type, message.url, JSON.stringify(message.context), message.parts_page]);
      return state.replyFor?.(message) ?? state.reply;
    },
  },
  permissions: { contains: async () => state.granted, onAdded: event('added'), onRemoved: event('removed') },
  scripting: { executeScript: async (o) => log.push(['script', o.files ?? o.args[0]]), getRegisteredContentScripts: async () => [], registerContentScripts: async () => {}, unregisterContentScripts: async () => {} },
  storage: {
    local: {
      get: async (defaults) => ({ ...(typeof defaults === 'object' ? defaults : {}), ...store }),
      set: async (o) => Object.assign(store, o),
      remove: async (k) => delete store[k],
    },
    session: {
      get: async (k) =>
        typeof k === 'string'
          ? k in session
            ? { [k]: session[k] }
            : {}
          : { ...k, ...Object.fromEntries(Object.keys(k).filter((x) => x in session).map((x) => [x, session[x]])) },
      set: async (o) => Object.assign(session, o),
      remove: async (k) => delete session[k],
    },
  },
  cookies: { getAll: async () => state.cookies },
  action: {
    setBadgeText: async (o) => {
      state.badge = o.text;
      log.push(['badge', o.text]);
    },
    setBadgeBackgroundColor: async () => {},
    setTitle: async () => {},
    getBadgeText: async () => state.badge,
  },
  webRequest: { onBeforeRequest: event('post'), onHeadersReceived: event('headers') },
  tabs: {
    onUpdated: event('tabUpdated'),
    onRemoved: event('tabRemoved'),
    query: async () => (state.activeTab ? [state.activeTab] : []),
    create: async (o) => {
      state.tabSeq = (state.tabSeq ?? 100) + 1;
      log.push(['tabCreate', o.url, o.active]);
      return { id: state.tabSeq, url: o.url };
    },
    remove: async (id) => log.push(['tabRemove', id]),
  },
};
chrome.storage.onChanged = event('storageChanged');

await import('../background.js');

const item = {
  id: 9,
  url: 'https://example.com/get',
  finalUrl: 'https://example.com/x.zip',
  mime: 'application/zip',
  totalBytes: 5 * 1024 * 1024,
  referrer: 'https://example.com/',
  filename: '/dl/x.zip',
};

function offer(over = {}) {
  log.length = 0;
  let suggested = 0;
  const returned = listeners.determining({ ...item, ...over }, () => {
    suggested += 1;
    log.push(['suggest']);
  });
  return { returned, suggested: () => suggested, done: () => new Promise((r) => setTimeout(r, 50)) };
}

test('all the browser events are wired up', () => {
  for (const name of ['determining', 'menu', 'installed', 'added', 'post']) {
    assert.equal(typeof listeners[name], 'function', name);
  }
});

test('a taken download is sent, cancelled, erased and badged', async () => {
  state.reply = { id: 1, ok: true, result: { download_id: 'dl_1' } };
  state.cookies = [{ name: 'SID', value: 'v', domain: 'example.com', path: '/', secure: true, hostOnly: true, session: true }];
  const run = offer();
  assert.equal(run.returned, true, 'holds the download until it decides');
  await run.done();
  const steps = log.map((entry) => entry[0]);
  assert.deepEqual(steps.slice(0, 2), ['native', 'cancel']);
  assert.ok(steps.includes('erase'));
  assert.equal(run.suggested(), 1);
  const native = log.find((entry) => entry[0] === 'native');
  assert.equal(native[2], 'https://example.com/x.zip');
  assert.match(native[3], /"SID"/);
  assert.deepEqual(noteShown(), { title: 'Downloading in rustdm', file: 'x.zip', line: '' });
});

test('a duplicate counts as handed over', async () => {
  state.reply = { id: 1, ok: false, error: { kind: 'duplicate', message: 'dup' } };
  const run = offer();
  await run.done();
  assert.ok(log.some((e) => e[0] === 'cancel'));
  assert.equal(noteShown().title, 'Already in rustdm');
});

test('a failure leaves the browser download alone and shows the red badge', async () => {
  state.reply = { id: 1, ok: false, error: { kind: 'not_running', message: 'no' } };
  const run = offer();
  await run.done();
  assert.ok(!log.some((e) => e[0] === 'cancel' || e[0] === 'erase'));
  assert.ok(log.some((e) => e[0] === 'badge' && e[1] === '!'));
  assert.equal(run.suggested(), 1);
  assert.match(store.lastError.message, /rdm daemon start/);
});

test('a download that is not taken over is released at once without a native call', async () => {
  const run = offer({ incognito: true });
  await run.done();
  assert.ok(!log.some((e) => e[0] === 'native'));
  assert.equal(run.suggested(), 1);
});

test('the context menu falls back to the browser when rustdm cannot take the link', async () => {
  state.reply = { id: 1, ok: false, error: { kind: 'host_missing', message: 'x' } };
  log.length = 0;
  listeners.installed({ reason: 'update' });
  listeners.menu({ menuItemId: 'rustdm-download-link', linkUrl: 'https://example.com/a.zip', pageUrl: 'https://example.com/' });
  await new Promise((r) => setTimeout(r, 50));
  assert.ok(log.some((e) => e[0] === 'native'));
  assert.deepEqual(log.find((e) => e[0] === 'download'), ['download', 'https://example.com/a.zip']);
});

test('if the browser cannot stop its own copy, nothing is erased and the note says so', async () => {
  state.reply = { id: 1, ok: true, result: { download_id: 'dl_1' } };
  state.cancelFails = true;
  const run = offer();
  await run.done();
  state.cancelFails = false;
  assert.ok(!log.some((e) => e[0] === 'erase'));
  assert.match(noteShown().title, /so does the browser/);
  assert.ok(log.some((e) => e[0] === 'badge' && e[1] === '!'));
  assert.equal(run.suggested(), 1, 'the browser keeps its download');
  assert.match(store.lastError.message, /twice/);
});

test('the context menu does nothing for a private window tab', async () => {
  log.length = 0;
  listeners.menu(
    { menuItemId: 'rustdm-download-link', linkUrl: 'https://example.com/a.zip' },
    { incognito: true },
  );
  await new Promise((r) => setTimeout(r, 50));
  assert.deepEqual(log, []);
});

test('a browser fallback that fails is reported instead of lost', async () => {
  state.reply = { id: 1, ok: false, error: { kind: 'host_missing', message: 'x' } };
  state.downloadFails = true;
  log.length = 0;
  listeners.menu(
    { menuItemId: 'rustdm-download-link', linkUrl: 'https://example.com/a.zip' },
    { incognito: false },
  );
  await new Promise((r) => setTimeout(r, 50));
  state.downloadFails = false;
  assert.ok(log.some((e) => e[0] === 'download'));
  assert.match(store.lastError.message, /browser could not start/);
});

test('"Open rustdm" on a note opens it, for this extension only', async () => {
  log.length = 0;
  for (const listen of allListeners.message) listen({ type: 'open_rustdm' }, { id: 'another' }, () => {});
  assert.deepEqual(log, []);
  for (const listen of allListeners.message) listen({ type: 'open_rustdm' }, { id: chrome.runtime.id }, () => {});
  assert.deepEqual(log.map((e) => e[1]), ['open']);
});

test('the page menu item is created', () => {
  log.length = 0;
  listeners.installed({ reason: 'update' });
  assert.ok(log.some((e) => e[0] === 'menu' && e[1] === 'rustdm-download-page'));
});

test('a blob video goes to rustdm, not to the browser', async () => {
  state.reply = { id: 1, ok: true, result: { download_id: 'dl_3' } };
  log.length = 0;
  listeners.menu(
    { menuItemId: 'rustdm-download-link', srcUrl: 'blob:https://e.com/1', mediaType: 'video', frameId: 0, pageUrl: 'https://e.com/watch' },
    { id: 7, url: 'https://e.com/watch', title: 'Clip', incognito: false },
  );
  await new Promise((r) => setTimeout(r, 50));
  assert.equal(log.find((e) => e[0] === 'download'), undefined);
  assert.deepEqual(log.find((e) => e[0] === 'native').slice(0, 3), ['native', 'add', 'https://e.com/watch']);
});

test('a blob link still falls back to the browser', async () => {
  log.length = 0;
  listeners.menu(
    { menuItemId: 'rustdm-download-link', linkUrl: 'blob:https://e.com/2', pageUrl: 'https://e.com/' },
    { id: 7, incognito: false },
  );
  await new Promise((r) => setTimeout(r, 50));
  assert.deepEqual(log.find((e) => e[0] === 'download'), ['download', 'blob:https://e.com/2']);
});

test('the page menu entry sends the page to rustdm', async () => {
  state.reply = { id: 1, ok: true, result: { download_id: 'dl_4' } };
  log.length = 0;
  listeners.menu(
    { menuItemId: 'rustdm-download-page', pageUrl: 'https://e.com/watch?v=9' },
    { id: 7, url: 'https://e.com/watch?v=9', title: 'Clip', incognito: false },
  );
  await new Promise((r) => setTimeout(r, 50));
  assert.deepEqual(log.find((e) => e[0] === 'native').slice(0, 3), ['native', 'add', 'https://e.com/watch?v=9']);
});

// Parts opened as tabs (N1f B).
function sendOpenParts(list) {
  return new Promise((resolve) => {
    const handled = (allListeners.message ?? []).some((fn) =>
      fn({ type: 'open_parts', list }, { id: chrome.runtime.id }, resolve),
    );
    if (!handled) resolve('not handled');
  });
}

test('Open the parts asks rustdm for a few pages and opens them as tabs, the first in front', async () => {
  chrome.runtime.id = 'self';
  delete session.partTabs;
  log.length = 0;
  state.replyFor = (m) =>
    m.type === 'parts_next' ? { id: m.id, ok: true, result: { pages: ['https://h.example/f/1', 'https://h.example/f/2'] } } : null;
  const reply = await sendOpenParts('parts_1');
  assert.deepEqual(reply, { ok: true, opened: 2 });
  assert.ok(log.some((e) => e[0] === 'native' && e[1] === 'parts_next'));
  assert.deepEqual(
    log.filter((e) => e[0] === 'tabCreate'),
    [
      ['tabCreate', 'https://h.example/f/1', true],
      ['tabCreate', 'https://h.example/f/2', false],
    ],
  );
  assert.deepEqual(
    session.partTabs.map((r) => [r.list, r.page]),
    [
      ['parts_1', 'https://h.example/f/1'],
      ['parts_1', 'https://h.example/f/2'],
    ],
  );
  state.replyFor = undefined;
});

test('a download from a part tab names its page, closes the tab and opens the next part', async () => {
  chrome.runtime.id = 'self';
  session.partTabs = [{ tabId: 7, list: 'parts_1', page: 'https://h.example/f/1' }];
  state.replyFor = (m) =>
    m.type === 'parts_next' ? { id: m.id, ok: true, result: { pages: ['https://h.example/f/3'] } } : null;
  state.reply = { id: 1, ok: true, result: { download_id: 'dl_9' } };
  const run = offer({ referrer: 'https://h.example/f/1', finalUrl: 'https://cdn.example/G.part01.rar' });
  await run.done();
  const add = log.find((e) => e[0] === 'native' && e[1] === 'add');
  assert.equal(add[4], 'https://h.example/f/1', 'the part page goes with the add');
  assert.ok(log.some((e) => e[0] === 'tabRemove' && e[1] === 7), 'its tab closes');
  assert.ok(log.some((e) => e[0] === 'tabCreate' && e[1] === 'https://h.example/f/3'), 'the next part opens');
  assert.deepEqual(session.partTabs.map((r) => r.page), ['https://h.example/f/3']);
  state.replyFor = undefined;
});

test('an ordinary download names no part page and closes no tab', async () => {
  session.partTabs = [{ tabId: 7, list: 'parts_1', page: 'https://h.example/f/1' }];
  state.activeTab = undefined;
  const run = offer();
  await run.done();
  const add = log.find((e) => e[0] === 'native' && e[1] === 'add');
  assert.equal(add[4], undefined);
  assert.ok(!log.some((e) => e[0] === 'tabRemove'));
});

test('rustdm hears from the extension when the browser starts and when it is added', async () => {
  for (const wake of [() => listeners.startup(), () => listeners.installed({ reason: 'install' })]) {
    log.length = 0;
    wake();
    await new Promise((r) => setTimeout(r, 20));
    assert.deepEqual(log.filter(([kind]) => kind === 'native').map(([, type]) => type), ['ping']);
  }
});
