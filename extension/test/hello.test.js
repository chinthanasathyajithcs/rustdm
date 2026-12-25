import assert from 'node:assert/strict';
import test from 'node:test';
import { HELLO_EVERY_MS, LOOK_AGAIN_MS, createHello } from '../lib/hello.js';

// `files` are rustdm's answers, one per ping; the last one repeats.
function setup({ files = [], known, busy = false } = {}) {
  const area = (data) => ({
    data,
    get: async (key) => (key in data ? { [key]: data[key] } : {}),
    set: async (values) => void Object.assign(data, values),
  });
  const seen = { pings: 0, reloads: 0, waits: [], clock: 1_000_000 };
  const local = area(known === undefined ? {} : { loadedFiles: known });
  const hello = createHello({
    ping: async () => {
      const answer = files[Math.min(seen.pings, files.length - 1)];
      seen.pings += 1;
      return { ok: true, result: { extension_files: answer } };
    },
    local,
    session: area({}),
    now: () => seen.clock,
    wait: async (ms) => void seen.waits.push(ms),
    busy: () => busy,
    reload: () => void (seen.reloads += 1),
  });
  return { hello, seen, local };
}

test('new files on disk reload the extension once, after a second look', async () => {
  const { hello, seen, local } = setup({ files: ['new'], known: 'old' });
  await hello.started();
  assert.deepEqual(seen.waits, [LOOK_AGAIN_MS]);
  assert.equal(seen.reloads, 1);
  assert.equal(local.data.loadedFiles, 'new');
  await hello.started();
  assert.equal(seen.reloads, 1);
});

test('files that are still being replaced are left alone', async () => {
  const { hello, seen, local } = setup({ files: ['half', 'new'], known: 'old' });
  await hello.started();
  assert.equal(seen.reloads, 0);
  assert.equal(local.data.loadedFiles, 'old', 'the next look still sees a change');
});

test('a download being handed over is not cut off', async () => {
  const { hello, seen, local } = setup({ files: ['new'], known: 'old', busy: true });
  await hello.started();
  assert.equal(seen.reloads, 0);
  assert.equal(local.data.loadedFiles, 'old');
});

test('the first look, unchanged files and a fresh load never reload', async () => {
  const first = setup({ files: ['a'] });
  await first.hello.started();
  assert.equal(first.local.data.loadedFiles, 'a');
  const same = setup({ files: ['a'], known: 'a' });
  await same.hello.started();
  const fresh = setup({ files: ['b'], known: 'a' });
  await fresh.hello.loaded();
  assert.equal(fresh.local.data.loadedFiles, 'b');
  assert.equal(first.seen.reloads + same.seen.reloads + fresh.seen.reloads, 0);
});

test("the store's copy, an older rustdm and no rustdm at all change nothing", async () => {
  const { hello, seen, local } = setup({ files: [undefined], known: 'old' });
  await hello.started();
  assert.equal(seen.reloads, 0);
  assert.equal(local.data.loadedFiles, 'old');
});

test('a worker that wakes often says hello every ten minutes', async () => {
  const { hello, seen } = setup({ files: ['a'], known: 'a' });
  await hello.due();
  seen.clock += HELLO_EVERY_MS - 1;
  await hello.due();
  assert.equal(seen.pings, 1);
  seen.clock += 1;
  await hello.due();
  assert.equal(seen.pings, 2);
});
