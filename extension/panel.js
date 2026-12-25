// The panel, the options page and the welcome page. Text goes in with
// textContent only; nothing from the host or the pages is parsed as HTML.

import { describeError, hostState, request } from './lib/native.js';
import { readLinks, seenPage } from './lib/seen.js';
import { partsLine } from './lib/parts.js';
import { downloadLine, isPaused, pauseEnd, pausedText, siteOf, withSiteOff, withSiteOn } from './lib/catching.js';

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
/** How often the list of downloads is asked for while the panel is open. */
const LIST_EVERY_MS = 1500;
let nextId = 100;

const ask = (message) =>
  request({ ...message, id: nextId++ }, { send: (host, m) => chrome.runtime.sendNativeMessage(host, m) });

async function currentTab() {
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true }).catch(() => []);
  return tab;
}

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

// The page in the current tab: catch on this site, and find its files.
async function showPage() {
  const tab = await currentTab();
  const site = siteOf(tab?.url);
  $('page-box').hidden = !site;
  if (!site) return;
  $('site-label').textContent = `Catch downloads on ${site}`;
  const { catchOffSites } = await chrome.storage.local.get({ catchOffSites: [] });
  $('site-on').checked = !(Array.isArray(catchOffSites) && catchOffSites.includes(site));
  $('site-on').onchange = async (event) => {
    const { catchOffSites: now } = await chrome.storage.local.get({ catchOffSites: [] });
    const next = event.target.checked ? withSiteOn(now, site) : withSiteOff(now, site);
    await chrome.storage.local.set({ catchOffSites: next });
  };
  $('find').onclick = async () => {
    $('find').disabled = true;
    const reply = await ask({ type: 'find_files', url: tab.url, ...(await pageAsShown(tab)) });
    $('find').disabled = false;
    if (reply.ok) window.close();
    else showMessage($('host'), describeError(reply.error));
  };
}

// The page's links as the browser shows it, for pages rustdm can't read by
// itself. Needs the all-sites permission; without it, rustdm reads the page.
async function pageAsShown(tab) {
  try {
    const [result] = await chrome.scripting.executeScript({ target: { tabId: tab.id }, func: readLinks });
    return seenPage(result?.result);
  } catch {
    return {};
  }
}

// The sites where catching is off, each with Turn on.
async function showCatchOff() {
  const { catchOffSites } = await chrome.storage.local.get({ catchOffSites: [] });
  const sites = Array.isArray(catchOffSites) ? catchOffSites : [];
  $('catch-off').replaceChildren(
    ...sites.map((site) => {
      const row = document.createElement('li');
      const name = document.createElement('span');
      name.textContent = site;
      const on = document.createElement('button');
      on.type = 'button';
      on.textContent = 'Turn on';
      on.setAttribute('aria-label', `Catch downloads on ${site} again`);
      on.addEventListener('click', () => {
        void chrome.storage.local.set({ catchOffSites: withSiteOn(sites, site) });
      });
      row.append(name, on);
      return row;
    }),
  );
  $('catch-off-box').hidden = sites.length === 0;
}

const clock = (ms) => new Date(ms).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });

async function showPause() {
  const { pausedUntil } = await chrome.storage.session.get('pausedUntil').catch(() => ({}));
  const paused = isPaused(pausedUntil, Date.now());
  $('pause-row').hidden = paused;
  $('paused-row').hidden = !paused;
  if (paused) $('paused-text').textContent = pausedText(pausedUntil, clock);
}

function showDownloads(reply) {
  $('downloads-box').hidden = !reply.ok;
  if (!reply.ok) return;
  const downloads = Array.isArray(reply.result?.downloads) ? reply.result.downloads : [];
  $('no-downloads').hidden = downloads.length > 0;
  $('downloads').replaceChildren(
    ...downloads.map((d) => {
      const row = document.createElement('li');
      const name = document.createElement('span');
      name.className = 'name';
      name.textContent = String(d.filename ?? '');
      const line = document.createElement('span');
      line.className = 'line';
      line.textContent = downloadLine(d, globalThis.rdmHover.formatBytes);
      row.append(name, line);
      return row;
    }),
  );
}

// Parts lists (N1f B): each with its progress and Open the parts.
function showParts(reply) {
  const lists = reply.ok && Array.isArray(reply.result?.parts) ? reply.result.parts : [];
  $('parts-box').hidden = lists.length === 0;
  $('parts').replaceChildren(
    ...lists.map((list) => {
      const row = document.createElement('li');
      const name = document.createElement('span');
      name.className = 'name';
      name.textContent = String(list.name ?? '');
      const line = document.createElement('span');
      line.className = 'line';
      line.textContent = partsLine(list);
      row.append(name, line);
      if (list.caught < list.total) {
        const open = document.createElement('button');
        open.type = 'button';
        open.className = 'chrome';
        open.textContent = 'Open the parts';
        open.addEventListener('click', async () => {
          open.disabled = true;
          const answer = await chrome.runtime.sendMessage({ type: 'open_parts', list: String(list.id) });
          open.disabled = false;
          if (!answer?.ok) showMessage($('host'), describeError(answer?.error));
        });
        row.append(open);
      }
      return row;
    }),
  );
}

async function refreshDownloads() {
  const reply = await ask({ type: 'list' });
  showDownloads(reply);
  showParts(reply);
}

function bindDownloadButtons() {
  $('pause-all').addEventListener('click', async () => showDownloads(await ask({ type: 'pause_all' })));
  $('resume-all').addEventListener('click', async () => {
    showDownloads(await ask({ type: 'resume_all' }));
    void chrome.runtime.sendMessage({ type: 'count' }).catch(() => {}); // the button counts them again
  });
  $('open').addEventListener('click', async () => {
    const reply = await ask({ type: 'open' });
    if (reply.ok) window.close();
    else showMessage($('host'), describeError(reply.error));
  });
  for (const button of document.querySelectorAll('[data-pause]')) {
    button.addEventListener('click', async () => {
      await chrome.storage.session.set({ pausedUntil: pauseEnd(button.dataset.pause, Date.now()) });
      await showPause();
    });
  }
  $('resume-catching').addEventListener('click', async () => {
    await chrome.storage.session.remove('pausedUntil');
    await showPause();
  });
}

async function showPermission() {
  const granted = await chrome.permissions.contains(ALL_URLS).catch(() => false);
  $('permission').hidden = granted;
}

async function showLastError() {
  const { lastError } = await chrome.storage.local.get('lastError');
  $('error-box').hidden = !lastError;
  if (lastError) showMessage($('error'), String(lastError.message ?? ''));
  // Seeing the problem is what clears its badge.
  if ((await chrome.action.getBadgeText({})) === '!') await chrome.action.setBadgeText({ text: '' });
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
    if (area === 'local' && 'catchOffSites' in changes) {
      void showCatchOff();
      void showPage();
    }
  });
  bindDownloadButtons();
  await Promise.all([
    showPermission(),
    showLastError(),
    showHost(),
    showOffSites(),
    showCatchOff(),
    showPage(),
    showPause(),
    refreshDownloads(),
  ]);
  setInterval(() => void refreshDownloads(), LIST_EVERY_MS);
}

void init();
