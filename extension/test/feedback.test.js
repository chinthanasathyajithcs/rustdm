// What the user sees after a download is caught (lib/feedback.js).
import assert from 'node:assert/strict';
import test from 'node:test';
import { COUNT_EVERY_MS, USER_WAIT_MS, createFeedback, takenNote, tally } from '../lib/feedback.js';
import { settle } from './fake-chrome.js';

// `lists` are the statuses the host answers with, one look after another.
function setUp(lists, { tab = { id: 7 }, scriptFails = 0 } = {}) {
  const seen = { badges: [], notes: [], waits: [], closed: 0, badge: '', title: '', local: {}, now: 1000, failures: scriptFails };
  const chrome = {
    action: {
      getBadgeText: async () => seen.badge,
      setBadgeText: async ({ text }) => {
        seen.badge = text;
        seen.badges.push(text);
      },
      setBadgeBackgroundColor: async ({ color }) => (seen.color = color),
      setTitle: async ({ title }) => (seen.title = title),
    },
    storage: { local: { set: async (o) => Object.assign(seen.local, o), remove: async (k) => delete seen.local[k] } },
    tabs: { query: async () => (tab ? [tab] : []) },
    scripting: {
      executeScript: async ({ target, args }) => {
        if (seen.failures-- > 0) throw new Error('Cannot access contents of the page.');
        if (args) seen.notes.push([target.tabId, args[0]]);
      },
    },
  };
  const feedback = createFeedback({
    chrome,
    openSession: () => ({
      request: async () => {
        const next = lists.shift();
        return next ? { ok: true, result: { downloads: next.map((status) => ({ status })) } } : { ok: false, error: {} };
      },
      close: () => (seen.closed += 1),
    }),
    now: () => seen.now,
    wait: async (ms) => {
      seen.waits.push(ms);
      seen.now += ms;
    },
  });
  return { feedback, seen };
}

test('running downloads are counted, and those that wait for the user apart', () => {
  const all = ['active', 'queued', 'retrying', 'pausing', 'paused', 'waiting', 'choosing'].map((status) => ({ status }));
  assert.deepEqual(tally(all), { running: 4, waiting: 2 });
  assert.deepEqual(tally(undefined), { running: 0, waiting: 0 });
});

test('the note says what happens next', () => {
  const ok = (result) => ({ ok: true, result });
  assert.deepEqual(takenNote(ok({ filename: 'a.zip' })), { title: 'Downloading in rustdm', file: 'a.zip', line: '' });
  assert.match(takenNote(ok({ filename: 'a.zip', choose_folder: true })).line, /where to save it/);
  assert.match(takenNote(ok({}), { name: 'A page', asks: true }).line, /qualities/);
  const twice = takenNote({ ok: false, error: { kind: 'duplicate' } }, { name: 'a.zip' });
  assert.deepEqual([twice.title, twice.file], ['Already in rustdm', 'a.zip']);
});

test('the button counts until nothing runs, over one connection', async () => {
  const { feedback, seen } = setUp([['active', 'queued'], ['active'], []]);
  await feedback.count();
  assert.deepEqual(seen.badges, ['2', '1', '']);
  assert.deepEqual(seen.waits, [COUNT_EVERY_MS, COUNT_EVERY_MS]);
  assert.equal(seen.title, 'rustdm');
  assert.equal(seen.closed, 1);
});

test('a download that waits for its folder is counted once it starts', async () => {
  const { feedback, seen } = setUp([['waiting'], ['active'], []]);
  await feedback.taken(null);
  await settle();
  assert.deepEqual(seen.badges, ['', '1', '']);
});

test('downloads left waiting for the user are not looked at for ever', async () => {
  const { feedback, seen } = setUp(Array.from({ length: 1000 }, () => ['choosing']));
  await feedback.taken(null);
  await settle();
  await settle();
  assert.equal(seen.waits.length, USER_WAIT_MS / COUNT_EVERY_MS);
});

test('a second download during a look is not missed', async () => {
  const { feedback, seen } = setUp([[], ['active'], []]);
  const first = feedback.count();
  void feedback.count();
  await first;
  assert.deepEqual(seen.badges, ['', '1', '']);
});

test('when rustdm is gone the number goes too', async () => {
  const { feedback, seen } = setUp([['active']]);
  await feedback.count();
  assert.equal(seen.badge, '');
  assert.equal(seen.closed, 1);
});

test('a problem stays on the button and on the page until a download works', async () => {
  const { feedback, seen } = setUp([['active'], [], []]);
  await feedback.failed({ kind: 'timeout' });
  await feedback.count();
  await settle();
  assert.equal(seen.badge, '!');
  assert.match(seen.local.lastError.message, /in time/);
  assert.equal(seen.notes[0][1].problem, true);
  await feedback.taken(null);
  await settle();
  assert.equal(seen.badge, '');
  assert.equal(seen.local.lastError, undefined);
});

test('the note goes to the tab in front, and is tried once more', async () => {
  const note = { title: 'Downloading in rustdm', file: 'a.zip', line: '' };
  const once = setUp([[]], { scriptFails: 1 });
  await once.feedback.taken(note);
  await settle();
  assert.deepEqual(once.seen.notes, [[7, note]]);
  for (const options of [{ scriptFails: 9 }, { tab: null }, { tab: { id: 7, incognito: true } }]) {
    const never = setUp([[]], options);
    await never.feedback.taken(note);
    await settle();
    assert.deepEqual(never.seen.notes, []);
  }
});
