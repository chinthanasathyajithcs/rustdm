// Renders the README pictures from the pages in this folder.
//   node render.mjs [name …]      (all of them without a name)
// Needs ffmpeg, and Playwright's Chromium: set PLAYWRIGHT to the folder of
// playwright-core, and CHROME to a browser if Playwright's own is not there.
import { execFile } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { promisify } from 'node:util';

const HERE = dirname(fileURLToPath(import.meta.url));
const OUT = join(HERE, '..');
const FPS = 20;
const PAGES_AT_ONCE = 16;
const QUALITY = '88';
const MOVING_QUALITY = '92';

const playwright = process.env.PLAYWRIGHT ? pathToFileURL(join(process.env.PLAYWRIGHT, 'index.mjs')).href : 'playwright-core';
const { chromium } = await import(playwright);
const run = promisify(execFile);
const ffmpeg = (...args) => run('ffmpeg', ['-v', 'error', '-y', ...args]);

async function open(browser, name, scale) {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: scale });
  await page.goto(`${pathToFileURL(join(HERE, `${name}.html`)).href}?still`);
  await page.evaluate(() => document.fonts.ready);
  return page;
}

const shot = (page, path) => page.locator('.b').first().screenshot({ path, omitBackground: true });

async function still(browser, folder, name, { as = name, before } = {}) {
  const page = await open(browser, name, 2);
  await before?.(page);
  const png = join(folder, `${as}.png`);
  await shot(page, png);
  await ffmpeg('-i', png, '-c:v', 'libwebp', '-quality', QUALITY, '-compression_level', '6', join(OUT, `${as}.webp`));
  await page.close();
}

/** The parts of a WebP file: `[name, bytes with its header]`. */
function chunksOf(file) {
  const bytes = readFileSync(file);
  const chunks = [];
  for (let at = 12; at < bytes.length; ) {
    const size = bytes.readUInt32LE(at + 4);
    const end = at + 8 + size + (size % 2);
    chunks.push([bytes.toString('latin1', at, at + 4), bytes.subarray(at, end)]);
    at = end;
  }
  return chunks;
}

/** Joins moving WebP pictures of one size into one that plays them in a row. */
function joinWebp(files, out) {
  const parts = files.map(chunksOf);
  const head = parts[0].filter(([name]) => name === 'VP8X' || name === 'ANIM');
  const frames = parts.flatMap((chunks) => chunks.filter(([name]) => name === 'ANMF'));
  const body = Buffer.concat([...head, ...frames].map(([, bytes]) => bytes));
  const start = Buffer.from('RIFF\0\0\0\0WEBP', 'latin1');
  start.writeUInt32LE(body.length + 4, 4);
  writeFileSync(out, Buffer.concat([start, body]));
}

// Each piece starts with a full picture, so nothing of the scene before stays behind.
async function moving(browser, folder, name) {
  const first = await open(browser, name, 1);
  const { loop, start, cuts } = await first.evaluate(() => ({ loop: window.LOOP, start: window.START, cuts: window.CUTS }));
  await first.close();
  const frames = loop * FPS;
  await Promise.all(Array.from({ length: PAGES_AT_ONCE }, async (_, worker) => {
    const page = await open(browser, name, 1);
    // One stretch for each page: neighbouring frames from different pages differ a little, and that costs size.
    const until = Math.round(((worker + 1) * frames) / PAGES_AT_ONCE);
    for (let i = Math.round((worker * frames) / PAGES_AT_ONCE); i < until; i += 1) {
      await page.evaluate((t) => window.show(t), start + i / FPS);
      await shot(page, join(folder, `${name}-${String(i).padStart(4, '0')}.png`));
    }
    await page.close();
  }));
  const starts = [...new Set([0, ...cuts.map((t) => Math.round((((t - start) % loop) + loop) % loop * FPS))])].sort((a, b) => a - b);
  const pieces = await Promise.all(starts.map(async (from, n) => {
    const piece = join(folder, `${name}-piece-${n}.webp`);
    const count = (starts[n + 1] ?? frames) - from;
    await ffmpeg('-framerate', String(FPS), '-start_number', String(from), '-i', join(folder, `${name}-%04d.png`), '-frames:v', String(count), '-c:v', 'libwebp_anim', '-loop', '0', '-quality', MOVING_QUALITY, '-compression_level', '4', piece);
    return piece;
  }));
  joinWebp(pieces, join(OUT, `${name}.webp`));
}

// The browser's pictures use the extension itself: point at the video, and press its Download button.
async function pressDownload(page) {
  await page.waitForTimeout(700);
  await page.mouse.move(870, 380);
  await page.waitForTimeout(700);
  await page.mouse.move(1145, 265);
  await page.waitForTimeout(700);
  await page.mouse.click(1058, 265);
  await page.waitForTimeout(900);
}

async function buttons(browser) {
  const page = await open(browser, 'buttons', 2);
  mkdirSync(join(OUT, 'buttons'), { recursive: true });
  for (const id of ['windows', 'linux', 'browser']) {
    await page.locator(`#${id}`).screenshot({ path: join(OUT, 'buttons', `${id}.png`), omitBackground: true });
  }
  await page.close();
}

const PICTURES = {
  'ask-your-ai': async (browser, folder) => {
    await still(browser, folder, 'ask-your-ai', { as: 'ask-your-ai-still' });
    await moving(browser, folder, 'ask-your-ai');
  },
  'why-rustdm': (browser, folder) => still(browser, folder, 'why-rustdm'),
  speed: (browser, folder) => still(browser, folder, 'speed'),
  // Needs antigravity.ico beside the page; see the note in it.
  'how-ai-apps-work': (browser, folder) => still(browser, folder, 'how-ai-apps-work'),
  'while-you-sleep': (browser, folder) => still(browser, folder, 'while-you-sleep'),
  'whats-next': (browser, folder) => still(browser, folder, 'whats-next'),
  browser: (browser, folder) => still(browser, folder, 'browser', { before: pressDownload }),
  buttons,
};

const wanted = process.argv.slice(2);
const folder = mkdtempSync(join(tmpdir(), 'rustdm-pictures-'));
const browser = await chromium.launch({ executablePath: process.env.CHROME || undefined });
try {
  for (const name of wanted.length ? wanted : Object.keys(PICTURES)) await PICTURES[name](browser, folder);
} finally {
  await browser.close();
  rmSync(folder, { recursive: true, force: true });
}
