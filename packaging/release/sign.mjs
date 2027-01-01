// Gets a release's files ready to upload: gives them their release names and
// writes the signed checksum list rustdm checks an update against.
//
//   node packaging/release/sign.mjs new-key <key file>
//     Makes the secret key and writes signing-key.pub beside this script.
//     The secret key stays outside the repository and never goes to GitHub.
//
//   node packaging/release/sign.mjs sign <version> <built files> <out> <key file>
//     <built files> holds the setup, the .deb and the .rpm that CI built.
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';

const PUBLIC_KEY_FILE = path.join(import.meta.dirname, 'signing-key.pub');
const SUMS = 'SHA256SUMS';
/** An Ed25519 key's 32 bytes stand at the end of its DER form. */
const KEY_BYTES = 32;

const publicHex = (key) =>
  key.export({ type: 'spki', format: 'der' }).subarray(-KEY_BYTES).toString('hex');

/** The names `src/update/install.rs` asks GitHub for, by the file's ending. */
const releaseNames = (version) => ({
  '.exe': `rustdm-setup-${version}.exe`,
  '.deb': `rustdm_${version}_amd64.deb`,
  '.rpm': `rustdm-${version}.x86_64.rpm`,
});

function newKey(keyFile) {
  const { privateKey, publicKey } = crypto.generateKeyPairSync('ed25519');
  fs.mkdirSync(path.dirname(keyFile), { recursive: true, mode: 0o700 });
  const pem = privateKey.export({ type: 'pkcs8', format: 'pem' });
  // "wx": an existing key is never replaced, or no update would install again.
  fs.writeFileSync(keyFile, pem, { flag: 'wx', mode: 0o600 });
  fs.writeFileSync(PUBLIC_KEY_FILE, `${publicHex(publicKey)}\n`);
  console.log(`secret key: ${keyFile}\npublic key: ${PUBLIC_KEY_FILE}`);
}

/** The one built file with this ending. */
function builtFile(folder, ending) {
  const found = fs
    .readdirSync(folder, { recursive: true })
    .filter((name) => name.endsWith(ending));
  if (found.length !== 1) {
    throw new Error(`${folder} has ${found.length} ${ending} files instead of one`);
  }
  return path.join(folder, found[0]);
}

function sign(version, built, out, keyFile) {
  const key = crypto.createPrivateKey(fs.readFileSync(keyFile));
  const known = fs.readFileSync(PUBLIC_KEY_FILE, 'utf8').split('\n');
  if (!known.includes(publicHex(crypto.createPublicKey(key)))) {
    throw new Error(`${keyFile} is not the key rustdm knows: every update would be refused`);
  }
  fs.mkdirSync(out, { recursive: true });
  const lines = Object.entries(releaseNames(version)).map(([ending, name]) => {
    const bytes = fs.readFileSync(builtFile(built, ending));
    fs.writeFileSync(path.join(out, name), bytes);
    return `${crypto.createHash('sha256').update(bytes).digest('hex')}  ${name}\n`;
  });
  const sums = lines.join('');
  fs.writeFileSync(path.join(out, SUMS), sums);
  fs.writeFileSync(path.join(out, `${SUMS}.sig`), crypto.sign(null, Buffer.from(sums), key));
  // For people who check the setup by hand, as the README explains.
  const setup = releaseNames(version)['.exe'];
  fs.writeFileSync(path.join(out, `${setup}.sha256`), lines.find((l) => l.includes(setup)));
  console.log(`${sums}signed: ${path.join(out, `${SUMS}.sig`)}`);
}

const [command, ...args] = process.argv.slice(2);
if (command === 'new-key' && args.length === 1) {
  newKey(...args);
} else if (command === 'sign' && args.length === 4) {
  sign(...args);
} else {
  console.error('use: sign.mjs new-key <key file>\n     sign.mjs sign <version> <built files> <out> <key file>');
  process.exitCode = 1;
}
