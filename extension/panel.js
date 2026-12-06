// The panel, the options page and the welcome page. Text goes in with
// textContent only; nothing from the host or the pages is parsed as HTML.

import { describeError, hostState, request } from './lib/native.js';

const ALL_URLS = { origins: ['<all_urls>'] };
const $ = (id) => document.getElementById(id);

// The metal colours (content/metal.css.js, loaded first) as CSS custom properties.
function applyMetal() {
  for (const [name, value] of Object.entries(globalThis.rdmMetal?.palette ?? {})) {
    document.documentElement.style.setProperty(`--rdm-${name.toLowerCase().replaceAll('_', '-')}`, value);
  }
}

// Put a message in `node`: plain text, with commands in backticks as code chips.
function showMessage(node, text) {
  node.replaceChildren(
    ...globalThis.rdmHover.messageParts(text).map((part) => {
      if (!part.code) return document.createTextNode(part.text);
      const code = document.createElement('code');
      code.textContent = part.text;
      return code;
    }),
  );
}

const BEAD_CLASS = { running: 'bead', idle: 'bead idle', problem: 'bead red' };

function bindSwitch(id, key) {
  return chrome.storage.local.get({ [key]: true }).then((stored) => {
    $(id).checked = stored[key] !== false;
    $(id).addEventListener('change', (event) => {
      void chrome.storage.local.set({ [key]: event.target.checked });
    });
  });
}

function describeHost(reply) {
  if (!reply.ok) return describeError(reply.error);
  const { daemon, host_version: hostVersion } = reply.result;
  return daemon.running
    ? `rustdm ${daemon.version} is running (host ${hostVersion}).`
    : 'rustdm is not running; it starts when the first download arrives.';
}

// The sites where the bar's ✕ menu turned the bar off, each with Turn on.
async function showOffSites() {
  const { barOffSites } = await chrome.storage.local.get({ barOffSites: [] });
  const sites = Array.isArray(barOffSites) ? barOffSites : [];
  const list = $('off-sites');
  list.replaceChildren(
    ...sites.map((site) => {
      const row = document.createElement('li');
      const name = document.createElement('span');
      name.textContent = site;
      const on = document.createElement('button');
      on.type = 'button';
      on.textContent = 'Turn on';
      on.setAttribute('aria-label', `Turn the bar on for ${site}`);
      on.addEventListener('click', () => {
        void chrome.storage.local.set({ barOffSites: globalThis.rdmHover.withSiteOn(sites, site) });
      });
      row.append(name, on);
      return row;
    }),
  );
  $('off-sites-box').hidden = sites.length === 0;
}

async function showPermission() {
  const granted = await chrome.permissions.contains(ALL_URLS).catch(() => false);
  $('permission').hidden = granted;
}

async function showLastError() {
  const { lastError } = await chrome.storage.local.get('lastError');
  $('error-box').hidden = !lastError;
  if (lastError) showMessage($('error'), String(lastError.message ?? ''));
  // Seeing the problem is what clears the badge.
  await chrome.action.setBadgeText({ text: '' });
}

async function showHost() {
  const reply = await request({ type: 'ping', id: 1 }, { send: (host, message) => chrome.runtime.sendNativeMessage(host, message) });
  $('bead').className = BEAD_CLASS[hostState(reply)];
  showMessage($('host'), describeHost(reply));
}

async function init() {
  applyMetal();
  await Promise.all([bindSwitch('enabled', 'enabled'), bindSwitch('videoBar', 'videoBar')]);
  $('grant').addEventListener('click', async () => {
    await chrome.permissions.request(ALL_URLS); // needs this click as its user gesture
    await showPermission();
  });
  chrome.storage.onChanged.addListener((changes, area) => {
    if (area === 'local' && 'barOffSites' in changes) void showOffSites();
  });
  await Promise.all([showPermission(), showLastError(), showHost(), showOffSites()]);
}

void init();
