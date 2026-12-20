// Makes the zip that is uploaded to the Chrome Web Store:
//
//   node packaging/chrome-store/pack.mjs
//
// It is the extension folder with three differences: no `key` in the manifest
// (the store signs with its own), site-video.js from this folder in place of
// lib/'s, and none of the page scripts that file leaves out.

import { mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { crc32, deflateRawSync } from 'node:zlib';

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = join(HERE, '..', '..');
const EXTENSION = join(ROOT, 'extension');
const OUT = join(ROOT, 'target', 'extension');
// Folder (under extension/) and the files taken from it.
const PACKED = [
  ['', /\.(js|html)$/],
  ['content', /\.js$/],
  ['icons', /\.png$/],
  ['lib', /\.js$/],
];
const SITE_VIDEO = 'lib/site-video.js';
const LEFT_OUT = ['content/preview-link.js'];

function storeManifest() {
  const { key: _ours, ...manifest } = JSON.parse(readFileSync(join(EXTENSION, 'manifest.json'), 'utf8'));
  return Buffer.from(`${JSON.stringify(manifest, null, 2)}\n`);
}

/** The store version's files: path in the zip to bytes. */
export function storeFiles() {
  const files = new Map([['manifest.json', storeManifest()]]);
  for (const [folder, wanted] of PACKED) {
    const names = readdirSync(join(EXTENSION, folder)).filter((name) => wanted.test(name)).sort();
    for (const name of names) {
      const path = folder ? `${folder}/${name}` : name;
      if (!LEFT_OUT.includes(path)) files.set(path, readFileSync(join(EXTENSION, path)));
    }
  }
  files.set(SITE_VIDEO, readFileSync(join(HERE, 'site-video.js')));
  return files;
}

const LOCAL_HEADER = 0x04034b50;
const CENTRAL_HEADER = 0x02014b50;
const END_OF_ZIP = 0x06054b50;
const ZIP_VERSION = 20;
const UTF8_NAMES = 0x0800;
const DEFLATED = 8;
// 1 January 2020 for every file, so the same files give the same zip.
const DOS_DATE = ((2020 - 1980) << 9) | (1 << 5) | 1;

function u16(...values) {
  const bytes = Buffer.alloc(values.length * 2);
  values.forEach((value, i) => bytes.writeUInt16LE(value, i * 2));
  return bytes;
}

function u32(...values) {
  const bytes = Buffer.alloc(values.length * 4);
  values.forEach((value, i) => bytes.writeUInt32LE(value, i * 4));
  return bytes;
}

/** The zip of `files` (path to bytes), as a Buffer. */
export function zip(files) {
  const locals = [];
  const centrals = [];
  let offset = 0;
  for (const [path, bytes] of files) {
    const name = Buffer.from(path);
    const packed = deflateRawSync(bytes);
    const facts = Buffer.concat([
      u16(ZIP_VERSION, UTF8_NAMES, DEFLATED, 0, DOS_DATE),
      u32(crc32(bytes), packed.length, bytes.length),
      u16(name.length, 0),
    ]);
    const local = Buffer.concat([u32(LOCAL_HEADER), facts, name, packed]);
    locals.push(local);
    centrals.push(Buffer.concat([u32(CENTRAL_HEADER), u16(ZIP_VERSION), facts, u16(0, 0, 0), u32(0, offset), name]));
    offset += local.length;
  }
  const central = Buffer.concat(centrals);
  const end = Buffer.concat([
    u32(END_OF_ZIP),
    u16(0, 0, files.size, files.size),
    u32(central.length, offset),
    u16(0),
  ]);
  return Buffer.concat([...locals, central, end]);
}

function main() {
  const files = storeFiles();
  const { version } = JSON.parse(files.get('manifest.json').toString('utf8'));
  const out = join(OUT, `rustdm-chrome-store-${version}.zip`);
  mkdirSync(OUT, { recursive: true });
  writeFileSync(out, zip(files));
  console.log(`${out} (${files.size} files)`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main();
