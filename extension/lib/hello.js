// Telling rustdm that this browser has the extension, and noticing that
// rustdm's update brought new extension files.
//
// rustdm answers a ping from the copy that comes with it (never the store's,
// which the browser updates) with a fingerprint of the files on disk. When it
// changes, the browser still runs the old files until the extension reloads.

/** The dashboard shows when each browser was last heard: say it this often. */
export const HELLO_EVERY_MS = 10 * 60 * 1000;
/** Setup may be halfway through the files, so a change is looked at twice. */
export const LOOK_AGAIN_MS = 20 * 1000;
const HELLO_AT = 'helloAt';
const FILES = 'loadedFiles';

/**
 * `ping()` asks rustdm, `local` and `session` are storage areas, `busy()` is
 * true while a download is being handed over, `reload()` reloads the extension.
 */
export function createHello({ ping, local, session, now, wait, busy, reload }) {
  async function hello() {
    await session.set({ [HELLO_AT]: now() }).catch(() => {});
    const reply = await ping();
    const files = reply?.ok ? reply.result?.extension_files : undefined;
    return typeof files === 'string' ? files : undefined;
  }

  const remember = (files) => local.set({ [FILES]: files });

  /** The browser has just loaded the files that are on disk. */
  async function loaded() {
    const files = await hello();
    if (files) await remember(files);
  }

  /** The browser or the worker started: the files may be newer than what runs. */
  async function started() {
    const files = await hello();
    if (!files) return;
    const known = (await local.get(FILES))?.[FILES];
    if (known === files) return;
    if (known === undefined) {
      await remember(files);
      return;
    }
    await wait(LOOK_AGAIN_MS);
    // Still changing, or in use: the next hello looks again.
    if ((await hello()) !== files || busy()) return;
    await remember(files); // first, so it can never reload twice for one change
    reload();
  }

  /** As `started`, unless rustdm was told a short while ago. */
  async function due() {
    const at = (await session.get(HELLO_AT).catch(() => ({})))?.[HELLO_AT];
    if (typeof at === 'number' && Math.abs(now() - at) < HELLO_EVERY_MS) return;
    await started();
  }

  return { loaded, started, due };
}
