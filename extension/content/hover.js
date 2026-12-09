// The video button (the steel tile; pointing at it slides out ✕ and Download)
// and its card, drawn on the page inside one closed shadow root (spec 8 and
// 9). The rules live in hover-logic.js; this file only reads the DOM and
// draws. Text goes in with textContent only, clicks count only when trusted,
// and nothing is posted to the page: the card talks to the extension
// background over one runtime port.
'use strict';

(() => {
  const H = globalThis.rdmHover;
  const E = globalThis.rdmMetal;
  if (!H || !E || globalThis.rdmHoverStarted || !globalThis.chrome?.runtime?.connect) return;
  globalThis.rdmHoverStarted = true;

  const CARD_PORT = 'rdm-card';
  const TICK_MS = 250;
  const BAR_HINT = 'Download this video with rustdm';
  const LOOKING = 'Looking up the video…';
  const PROTECTED = "This video is protected and can't be saved.";

  const memory = H.createMemory();
  const SVG = 'http://www.w3.org/2000/svg';
  // The bar's corner, chosen once each time it shows for a video.
  const CORNER_PROBE_PX = 24;
  const LEAVE_MS = 160;
  const CONTROL = 'button, [role="button"], a[href], input, select';
  const tracked = new Set();
  let bar = H.createBar();
  let ui = null; // {host, layer, barEl, cardEl, barFor, corner}
  let card = null; // {video, port, view, othersOpen}
  let ticker = null;
  let pointer = null;
  let frameQueued = false;
  let crabTemplate = null;
  let followFrame = 0;
  let recheck = 0;
  // Where the pointer rests (spec 1f): {video, since, onBar}, or null.
  let rest = null;
  // A video's lookup on a page address: {page, found}; `found` is null while
  // asked, or when nothing was found.
  const peeked = new WeakMap();
  const lookupOf = (video) => H.answerOn(peeked.get(video), location.href);
  // The page script is registered only while both switches are on; a switch
  // turned off later stops it in pages that are already open.
  const switches = { enabled: true, videoBar: true };
  // The bar is off on this site (the ✕ menu's "Hide on"; the panel undoes it).
  let siteOff = false;
  let off = false;
  // The pointer or the keyboard is on the bar: its slide-out is open.
  let barHover = false;
  let barFocus = false;
  let leaveTimer = 0;

  const now = () => Date.now();
  const viewport = () => ({ width: document.documentElement.clientWidth || innerWidth, height: document.documentElement.clientHeight || innerHeight });
  const isVisible = (el) =>
    typeof el.checkVisibility === 'function' ? el.checkVisibility({ opacityProperty: true, visibilityProperty: true }) : true;

  function el(tag, className, text) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined) node.textContent = text;
    return node;
  }

  function onTrusted(node, type, handler) {
    node.addEventListener(type, (event) => {
      if (!event.isTrusted) return;
      event.preventDefault();
      event.stopPropagation();
      handler(event);
    });
  }

  function icon(text, kept) {
    const template = kept ?? new DOMParser().parseFromString(text, 'image/svg+xml').documentElement;
    const svg = document.importNode(template, true);
    svg.setAttribute('aria-hidden', 'true');
    return { svg, template };
  }

  // A small drawn icon (no font glyph), centred by its own box.
  function drawn(paths, color) {
    const svg = document.createElementNS(SVG, 'svg');
    svg.setAttribute('viewBox', '0 0 10 10');
    svg.setAttribute('width', '10');
    svg.setAttribute('height', '10');
    svg.setAttribute('aria-hidden', 'true');
    const path = document.createElementNS(SVG, 'path');
    path.setAttribute('d', paths);
    for (const [name, value] of [['fill', 'none'], ['stroke', color], ['stroke-width', '1.6'], ['stroke-linecap', 'round'], ['stroke-linejoin', 'round']]) {
      path.setAttribute(name, value);
    }
    svg.append(path);
    return svg;
  }
  const cross = () => drawn('M2 2 8 8M8 2 2 8', 'currentColor');
  const arrow = () => drawn('M5 1.5v7M2 5.5 5 8.5 8 5.5', 'currentColor');

  // Download in chrome: a label trimmed to its letters and a drawn arrow, so
  // both sit on one centre line.
  function downloadButton(spoken) {
    const go = el('button', 'go');
    go.type = 'button';
    if (spoken) {
      go.title = spoken;
      go.setAttribute('aria-label', spoken);
    }
    go.append(el('span', 'label', 'Download'), arrow());
    return go;
  }

  // The bar and the card each draw the icon in one shadow root, so each copy
  // gets its own gradient ids: a url(#id) must never point into a hidden copy.
  let crabCount = 0;
  function crab() {
    const { svg, template } = icon(E.crab, crabTemplate);
    crabTemplate = template;
    crabCount += 1;
    const suffix = `-rdm${crabCount}`;
    for (const node of svg.querySelectorAll('[id]')) node.id += suffix;
    for (const node of svg.querySelectorAll('*')) {
      for (const name of ['fill', 'stroke']) {
        const value = node.getAttribute(name);
        if (value?.startsWith('url(#')) node.setAttribute(name, value.replace(/\)$/, `${suffix})`));
      }
    }
    svg.setAttribute('class', 'crab');
    return svg;
  }


  // --- Videos on the page ---------------------------------------------------

  function track(video) {
    if (tracked.has(video)) return;
    tracked.add(video);
    video.addEventListener('playing', onPlaying);
  }

  function trackWithin(node) {
    if (node.nodeType !== Node.ELEMENT_NODE) return;
    if (node.tagName === 'VIDEO') track(node);
    else node.querySelectorAll?.('video').forEach(track);
  }

  function onPlaying(event) {
    if (off) return;
    const video = event.currentTarget;
    const seen = { muted: video.muted, volume: video.volume, rect: video.getBoundingClientRect(), visible: isVisible(video) };
    if (H.shouldShowOnPlay(seen)) dispatch({ type: 'played', video, now: now() });
  }

  // Topmost first: the videos the browser finds under the pointer, then any
  // other tracked video there (a player layer with pointer-events: none).
  function candidatesAt(x, y) {
    for (const video of tracked) if (!video.isConnected) tracked.delete(video);
    if (tracked.size === 0) return [];
    const seen = new Set();
    const ordered = [];
    for (const node of document.elementsFromPoint(x, y)) {
      if (node.tagName === 'VIDEO' && tracked.has(node)) {
        seen.add(node);
        ordered.push(node);
      }
    }
    for (const video of [...tracked].reverse()) if (!seen.has(video)) ordered.push(video);
    return ordered.map((video) => ({ video, rect: video.getBoundingClientRect(), visible: () => isVisible(video) }));
  }

  // The bar counts a few pixels around it, so the gap to the video is part of it.
  function insideOwnUi(x, y) {
    const bar = ui?.barEl?.isConnected && H.inflate(ui.barEl.getBoundingClientRect(), H.GAP_PX + 2);
    const menu = ui?.barEl?.querySelector('.menu');
    const menuBox = menu && H.inflate(menu.getBoundingClientRect(), H.GAP_PX + 2);
    const cardBox = ui?.cardEl?.isConnected && ui.cardEl.getBoundingClientRect();
    return [bar, menuBox, cardBox].some((box) => box && H.containsPoint(box, x, y));
  }

  function onPointer() {
    frameQueued = false;
    if (!pointer || off || (tracked.size === 0 && !bar.video)) return;
    if (!chrome.runtime?.id) {
      stopForGood();
      return;
    }
    const { x, y } = pointer;
    if (bar.video && insideOwnUi(x, y)) {
      noteRest(bar.video, true);
      dispatch({ type: 'hover', video: bar.video, now: now() });
      maybePeek();
      return;
    }
    const found = H.pickHovered(candidatesAt(x, y), x, y);
    if (found) noteRest(found.video, false);
    else rest = null;
    if (found) dispatch({ type: 'hover', video: found.video, now: now() });
    else if (bar.video || bar.pending) dispatch({ type: 'away', now: now() });
    maybePeek();
    // A pointer resting on a video sends no more moves: look again once the wait is over.
    clearTimeout(recheck);
    if (bar.pending) recheck = setTimeout(onPointer, H.HOVER_DELAY_MS + 10);
  }

  // What lies at one point of a video's corner, topmost first: the video
  // itself, or `{interactive, rect}` for anything of the page above it.
  function stackAt(video, x, y) {
    return document
      .elementsFromPoint(x, y)
      .filter((node) => node !== ui?.host)
      .map((node) => {
        if (node === video) return video;
        const control = node.closest?.(CONTROL);
        return { interactive: Boolean(control), rect: (control ?? node).getBoundingClientRect() };
      });
  }

  // The page's own control in the top-right (a YouTube preview's speaker)
  // sends the bar to the top-left.
  function cornerFor(video) {
    const box = video.getBoundingClientRect();
    const y = box.top + CORNER_PROBE_PX;
    const busy = (x) => H.cornerBusy(stackAt(video, x, y), video, box);
    return H.barCorner({ rightBusy: busy(box.right - CORNER_PROBE_PX), leftBusy: busy(box.left + CORNER_PROBE_PX) });
  }

  // --- The lookup before the click (spec 1f) ------------------------------

  function noteRest(video, onBar) {
    if (rest?.video !== video || rest.onBar !== onBar) rest = { video, since: now(), onBar };
  }

  // What the background needs to find the video's source, as for a card.
  function sourceFields(video) {
    const box = video.getBoundingClientRect();
    return {
      currentSrc: String(video.currentSrc || ''),
      at: { x: Math.round(box.left + box.width / 2), y: Math.round(box.top + box.height / 2) },
      link: H.videoLink(video, location.href),
      videos: document.querySelectorAll('video').length,
    };
  }

  function maybePeek() {
    const video = bar.video;
    if (!video || rest?.video !== video || video.mediaKeys) return;
    const due = H.lookupDue({ restingSince: rest.since, onBar: rest.onBar, now: now(), entry: lookupOf(video) });
    if (!due) return;
    const page = location.href;
    peeked.set(video, { page, found: null });
    let asked;
    try {
      asked = chrome.runtime.sendMessage({ type: 'peek', ...sourceFields(video) });
    } catch {
      stopForGood(); // the extension was updated or removed: this copy is left over
      return;
    }
    // No answer leaves the list to rustdm's own lookup; the entry says when
    // to ask again.
    const settle = (reply) => {
      if (peeked.get(video)?.page !== page) return;
      peeked.set(video, H.entryAfterPeek(page, reply, now()));
      if (bar.video === video) draw();
    };
    Promise.resolve(asked).then(settle, () => settle(null));
  }

  // --- The bar ------------------------------------------------------------

  // Every event carries the page address: the bar's memory is per video page.
  function dispatch(event) {
    bar = H.barStep(bar, { page: location.href, ...event }, memory);
    draw();
  }

  function ensureUi() {
    if (ui) return ui;
    const host = document.createElement('div');
    for (const [name, value] of [['all', 'initial'], ['position', 'fixed'], ['inset', '0 auto auto 0'], ['width', '0'], ['height', '0'], ['z-index', '2147483647']]) {
      host.style.setProperty(name, value, 'important');
    }
    const shadow = host.attachShadow({ mode: 'closed' });
    if ('adoptedStyleSheets' in shadow && typeof CSSStyleSheet === 'function') {
      const sheet = new CSSStyleSheet();
      sheet.replaceSync(E.css);
      shadow.adoptedStyleSheets = [sheet];
    } else {
      shadow.append(el('style', '', E.css));
    }
    const layer = el('div', 'layer');
    // Keys pressed in the card stay in it (a video page's shortcuts would
    // seek or change the volume); Escape still reaches the page.
    for (const type of ['keydown', 'keyup', 'keypress']) {
      layer.addEventListener(type, (event) => {
        if (event.key !== 'Escape') event.stopPropagation();
      });
    }
    shadow.append(layer);
    ui = { host, layer, barEl: null, cardEl: null, barFor: null, corner: 'right' };
    placeHost();
    return ui;
  }

  function placeHost() {
    if (!ui) return;
    const parent = H.fullscreenParent(document.fullscreenElement, document.documentElement);
    if (ui.host.parentNode !== parent) parent.append(ui.host);
  }

  // The steel tile; pointing at it (or tabbing to it) slides out ✕ and
  // Download. Download always shows the list first.
  function buildBar() {
    const root = el('div', 'bar');
    const reveal = el('span', 'reveal');
    const go = downloadButton(BAR_HINT);
    onTrusted(go, 'click', () => toggleCard(bar.video, 'list'));
    const close = el('button', 'x');
    close.type = 'button';
    close.title = 'Hide';
    close.setAttribute('aria-label', 'Hide');
    close.setAttribute('aria-haspopup', 'menu');
    close.setAttribute('aria-expanded', 'false');
    close.append(cross());
    onTrusted(close, 'click', () => toggleHideMenu(root, close));
    reveal.append(close, el('span', 'sep'), go);
    root.append(reveal, crab());
    root.addEventListener('pointerenter', () => setBarHover(true));
    root.addEventListener('pointerleave', () => setBarHover(false));
    root.addEventListener('focusin', () => setBarFocus(true));
    root.addEventListener('focusout', (event) => setBarFocus(root.contains(event.relatedTarget)));
    return root;
  }

  function setBarHover(on) {
    barHover = on;
    showOpen();
  }

  function setBarFocus(on) {
    barFocus = on;
    showOpen();
  }

  function showOpen() {
    const open = Boolean(card) || barHover || barFocus || Boolean(ui?.barEl?.querySelector('.menu'));
    ui?.barEl?.classList.toggle('open', open);
  }

  // ✕ opens a small menu: hide for this video, or on this whole site.
  function toggleHideMenu(root, close) {
    const open = root.querySelector('.menu');
    close.setAttribute('aria-expanded', String(!open));
    if (open) {
      open.remove();
      showOpen();
      return;
    }
    const menu = el('div', 'menu');
    menu.setAttribute('role', 'menu');
    const item = (text, action) => {
      const button = el('button', 'item', text);
      button.type = 'button';
      button.setAttribute('role', 'menuitem');
      onTrusted(button, 'click', action);
      return button;
    };
    const video = bar.video;
    const site = H.siteOf(location.hostname);
    menu.append(
      item('Hide for this video', () => {
        if (card?.video === video) closeCard();
        dispatch({ type: 'dismiss', video });
      }),
    );
    if (site) menu.append(item(`Hide on ${site}`, () => void turnSiteOff(site)));
    menu.addEventListener('keydown', (event) => {
      if (event.key !== 'Escape') return;
      event.stopPropagation();
      menu.remove();
      close.setAttribute('aria-expanded', 'false');
      showOpen();
      close.focus({ preventScroll: true });
    });
    root.append(menu);
    showOpen();
    menu.querySelector('.item')?.focus({ preventScroll: true });
  }

  // The bar goes from every page of `site`; the toolbar panel turns it back on.
  async function turnSiteOff(site) {
    siteOff = true;
    off = true;
    hideAll();
    try {
      const { barOffSites } = await chrome.storage.local.get({ barOffSites: [] });
      const sites = Array.isArray(barOffSites) ? barOffSites : [];
      await chrome.storage.local.set({ barOffSites: H.withSiteOff(sites, site) });
    } catch {
      stopForGood(); // the extension was updated or removed: this copy is left over
    }
  }

  function draw() {
    if (!bar.video && !card) {
      fadeOutBar(removeUi);
      return;
    }
    const { layer } = ensureUi();
    if (bar.video) {
      clearTimeout(leaveTimer);
      if (ui.barEl?.classList.contains('leaving') || (ui.barEl && ui.barFor !== bar.video)) dropBar();
      if (!ui.barEl) {
        ui.corner = cornerFor(bar.video);
        ui.barFor = bar.video;
        ui.barEl = layer.appendChild(buildBar());
        ui.barEl.classList.toggle('left', ui.corner === 'left');
      }
      showOpen();
      placeBar();
    } else if (ui.barEl) {
      fadeOutBar(() => {});
    }
    if (card) placeCard();
    ticker ??= setInterval(onTick, TICK_MS);
    followFrame ||= requestAnimationFrame(follow);
  }

  function dropBar() {
    ui.barEl?.remove();
    ui.barEl = null;
    ui.barFor = null;
    barHover = false;
    barFocus = false;
  }

  // The bar fades out, then goes; `after` runs once it is gone.
  function fadeOutBar(after) {
    if (!ui?.barEl) {
      after();
      return;
    }
    if (ui.barEl.classList.contains('leaving')) return;
    ui.barEl.classList.add('leaving');
    clearTimeout(leaveTimer);
    leaveTimer = setTimeout(() => {
      if (!ui?.barEl?.classList.contains('leaving')) return;
      dropBar();
      if (!bar.video && !card) after();
    }, LEAVE_MS);
  }

  // While shown, the bar and card move with the video in the same frame the
  // page scrolls or the player resizes, instead of catching up later.
  function follow() {
    followFrame = 0;
    if (!ui) return;
    placeBar();
    if (card) placeCard();
    followFrame = requestAnimationFrame(follow);
  }

  function moveTo(node, left, top) {
    const x = `${left}px`;
    const y = `${top}px`;
    if (node.style.left !== x) node.style.left = x;
    if (node.style.top !== y) node.style.top = y;
  }

  function placeBar() {
    if (!ui?.barEl || !bar.video) return;
    const box = ui.barEl.getBoundingClientRect();
    const size = { width: box.width, height: box.height };
    const place = H.barPlacement(bar.video.getBoundingClientRect(), viewport(), size, ui.corner);
    moveTo(ui.barEl, place.left, place.top);
  }

  function onTick() {
    const video = bar.video;
    if (video) {
      const rect = video.getBoundingClientRect();
      const { width, height } = viewport();
      const away = !video.isConnected || rect.bottom <= 0 || rect.top >= height || rect.right <= 0 || rect.left >= width;
      dispatch(away ? { type: 'gone', video } : { type: 'tick', now: now() });
      if (!away) maybePeek();
    } else {
      draw();
    }
  }

  function removeUi() {
    clearTimeout(leaveTimer);
    barHover = false;
    barFocus = false;
    clearInterval(ticker);
    ticker = null;
    cancelAnimationFrame(followFrame);
    followFrame = 0;
    ui?.host.remove();
    ui = null;
  }

  // --- The card -----------------------------------------------------------

  // `mode` 'list': the card shows the quality list (or a plain file's info);
  // nothing downloads before a pick.
  function toggleCard(video, mode) {
    if (!video) return;
    if (card?.video === video) {
      closeCard();
      return;
    }
    closeCard();
    const title = document.title || location.host;
    // A protected (DRM) video can't be saved by anyone: say so without asking rustdm.
    if (video.mediaKeys) {
      card = { video, port: null, view: { phase: 'failed', title, message: PROTECTED, others: [] }, othersOpen: false };
      dispatch({ type: 'card', open: true, now: now() });
      renderCard();
      return;
    }
    let port;
    try {
      port = chrome.runtime.connect({ name: CARD_PORT });
    } catch {
      stopForGood(); // the extension was updated or removed: this copy is left over
      return;
    }
    card = { video, port, view: { phase: 'looking', title, others: [] }, othersOpen: false };
    port.onMessage.addListener((message) => {
      if (card?.port !== port || message?.type !== 'view' || typeof message.view !== 'object') return;
      card.view = message.view;
      card.othersOpen = false;
      renderCard();
    });
    port.onDisconnect.addListener(() => {
      if (card?.port === port) closeCard();
    });
    port.postMessage({ type: 'open', mode, ...sourceFields(video) });
    dispatch({ type: 'card', open: true, now: now() });
    renderCard();
  }

  function closeCard() {
    if (!card) return;
    const { port } = card;
    card = null;
    try {
      port?.disconnect();
    } catch {
      // Already gone.
    }
    ui?.cardEl?.remove();
    if (ui) ui.cardEl = null;
    dispatch({ type: 'card', open: false, now: now() });
  }

  function send(message) {
    try {
      card?.port?.postMessage(message);
    } catch {
      closeCard();
    }
  }

  // A message with a bead in front; commands in backticks become chips.
  function messageLine(className, text, bead) {
    const line = el('div', `message ${className}`);
    const body = el('span', 'text');
    for (const part of H.messageParts(text)) body.append(part.code ? el('code', '', part.text) : document.createTextNode(part.text));
    line.append(bead, body);
    return line;
  }

  function bead(kind) {
    return el('span', kind === 'red' ? 'bead red' : 'bead');
  }

  function dots() {
    const node = el('span', 'dots');
    node.append(el('span'), el('span'), el('span'));
    return node;
  }

  function rowsFor(view) {
    const rows = el('div', 'rows');
    rows.setAttribute('role', 'list');
    view.choices.forEach((choice, index) => {
      const cells = H.choiceRow(choice);
      const row = el('button', index === view.defaultIndex ? 'row default' : 'row');
      row.type = 'button';
      row.append(
        el('span', 'marker', index === view.defaultIndex ? '▸' : ''),
        el('span', 'label', cells.label),
        el('span', 'container', cells.container),
        el('span', 'size', cells.size),
      );
      onTrusted(row, 'click', () => {
        if (rows.dataset.sent) return;
        rows.dataset.sent = '1';
        rows.querySelectorAll('.row').forEach((r) => r.setAttribute('aria-disabled', 'true'));
        send({ type: 'choose', choiceId: String(choice.id) });
      });
      rows.append(row);
    });
    rows.addEventListener('keydown', (event) => {
      if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
      const all = [...rows.querySelectorAll('.row')];
      const at = all.indexOf(event.target);
      if (at === -1) return;
      event.preventDefault();
      all[(at + (event.key === 'ArrowDown' ? 1 : all.length - 1)) % all.length].focus();
    });
    return rows;
  }

  function bodyFor(view) {
    const body = el('div', 'body');
    switch (view.phase) {
      case 'choosing':
        if (typeof view.durationSecs === 'number') body.append(el('div', 'duration', H.formatDuration(view.durationSecs)));
        body.append(rowsFor(view));
        break;
      case 'started': {
        const line = messageLine('started', 'Downloading in rustdm', bead('metal'));
        line.querySelector('.text').append(el('span', 'file', String(view.filename ?? '')));
        body.append(line);
        break;
      }
      case 'failed':
        body.append(messageLine('failed well', String(view.message ?? ''), bead('red')));
        break;
      case 'note':
        body.append(messageLine('note', String(view.message ?? ''), bead('metal')));
        break;
      case 'confirm':
        body.append(confirmFor(view.file ?? {}));
        break;
      default:
        body.append(messageLine('looking', LOOKING, dots()));
    }
    return body;
  }

  // A plain file has one quality: its name, type and size, and Download.
  function confirmFor(file) {
    const box = el('div', 'confirm');
    const size = typeof file.size_bytes === 'number' ? H.formatBytes(file.size_bytes) : 'Size not known yet';
    const meta = [file.container, size].filter(Boolean).join(' · ');
    const go = downloadButton();
    onTrusted(go, 'click', () => {
      if (go.getAttribute('aria-disabled') === 'true') return;
      go.setAttribute('aria-disabled', 'true');
      send({ type: 'confirm' });
    });
    box.append(el('div', 'name', String(file.name ?? '')), go, el('div', 'meta', meta));
    return box;
  }

  function footFor(view) {
    const others = Array.isArray(view.others) ? view.others : [];
    if (others.length === 0) return null;
    const foot = el('div', 'foot');
    const toggle = el('button', 'toggle', `Other sources (${others.length})`);
    toggle.type = 'button';
    toggle.setAttribute('aria-expanded', String(card.othersOpen));
    onTrusted(toggle, 'click', () => {
      card.othersOpen = !card.othersOpen;
      renderCard();
    });
    foot.append(toggle);
    if (card.othersOpen) {
      const list = el('div', 'others');
      for (const other of others) {
        const button = el('button', 'other', String(other.label ?? ''));
        button.type = 'button';
        onTrusted(button, 'click', () => {
          const source = other.key === 'page' ? { type: 'page' } : { type: 'caught', id: String(other.key) };
          card.view = { ...card.view, phase: 'looking' };
          card.othersOpen = false;
          renderCard();
          send({ type: 'use', source });
        });
        list.append(button);
      }
      foot.append(list);
    }
    return foot;
  }

  function renderCard() {
    if (!card) return;
    const { layer } = ensureUi();
    const view = card.view;
    const root = el('div', 'card');
    root.setAttribute('role', 'dialog');
    root.setAttribute('aria-label', 'rustdm');
    const head = el('div', 'head');
    const close = el('button', 'x');
    close.type = 'button';
    close.setAttribute('aria-label', 'Close');
    close.append(cross());
    onTrusted(close, 'click', closeCard);
    head.append(crab(), el('span', 'name', 'rustdm'), close);
    root.append(head, el('div', 'title', String(view.title ?? '')), bodyFor(view));
    const foot = footFor(view);
    if (foot) root.append(foot);
    const hadFocus = ui.cardEl?.contains(ui.layer.getRootNode().activeElement);
    if (ui.cardEl) ui.cardEl.replaceWith(root);
    else layer.append(root);
    ui.cardEl = root;
    draw();
    const focusTarget = root.querySelector('.row.default') ?? root.querySelector('.row') ?? root.querySelector('.confirm .go') ?? (hadFocus ? close : null);
    focusTarget?.focus({ preventScroll: true });
  }

  function placeCard() {
    if (!ui?.cardEl) return;
    const size = ui.cardEl.getBoundingClientRect();
    const anchor = ui.barEl?.getBoundingClientRect() ?? ui.cardEl.getBoundingClientRect();
    const place = H.cardPlacement(anchor, viewport(), { width: size.width, height: size.height }, ui.corner);
    moveTo(ui.cardEl, place.left, place.top);
  }

  function setSwitches(changes) {
    for (const key of Object.keys(switches)) {
      if (key in changes) switches[key] = changes[key].newValue !== false;
    }
    if ('barOffSites' in changes) siteOff = H.isSiteOff(changes.barOffSites.newValue, location.hostname);
    off = !(switches.enabled && switches.videoBar) || siteOff;
    if (off) hideAll();
  }

  function hideAll() {
    closeCard();
    bar = H.createBar();
    removeUi();
  }

  // After an extension update this copy can no longer reach the extension:
  // it takes its bar away and stays quiet until the page is reloaded.
  function stopForGood() {
    off = true;
    switches.enabled = false;
    hideAll();
  }

  // --- Page events --------------------------------------------------------

  chrome.storage?.onChanged?.addListener((changes, area) => {
    if (area === 'local') setSwitches(changes);
  });
  chrome.storage?.local
    ?.get({ barOffSites: [] })
    .then((stored) => setSwitches({ barOffSites: { newValue: stored.barOffSites } }))
    .catch(() => {});

  addEventListener(
    'pointermove',
    (event) => {
      pointer = { x: event.clientX, y: event.clientY };
      if (!frameQueued) {
        frameQueued = true;
        requestAnimationFrame(onPointer);
      }
    },
    { capture: true, passive: true },
  );
  document.documentElement.addEventListener('pointerleave', () => {
    pointer = null;
    if (bar.video || bar.pending) dispatch({ type: 'away', now: now() });
  });
  addEventListener(
    'pointerdown',
    (event) => {
      if (event.isTrusted && card && ui && !event.composedPath().includes(ui.host)) closeCard();
    },
    true,
  );
  addEventListener(
    'keydown',
    (event) => {
      if (event.isTrusted && card && event.key === 'Escape') closeCard();
    },
    true,
  );
  // A card in a hidden tab stops asking rustdm until the tab is shown again.
  document.addEventListener('visibilitychange', () => {
    if (card?.port) send({ type: 'visible', visible: !document.hidden });
  });
  document.addEventListener('fullscreenchange', () => {
    placeHost();
    if (ui) draw();
  });

  document.querySelectorAll('video').forEach(track);
  new MutationObserver((records) => {
    for (const record of records) record.addedNodes.forEach(trackWithin);
    if (bar.video && !bar.video.isConnected) dispatch({ type: 'gone', video: bar.video });
  }).observe(document.documentElement, { childList: true, subtree: true });
})();
