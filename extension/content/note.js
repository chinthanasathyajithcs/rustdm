// The short note a page shows after a download went to rustdm (or didn't).
// Put in the page by lib/feedback.js. Classic script: sets globalThis.rdmNote.
// Text goes in with textContent only; the page can neither read nor click it.
'use strict';

(() => {
  if (globalThis.rdmNote) return;
  const { css: metalCss, crab } = globalThis.rdmMetal;
  const SHOWN_MS = 6000;
  const PROBLEM_MS = 14_000;
  const css = `
.note {
  position: fixed; top: 16px; right: 16px; width: 320px; max-width: calc(100vw - 32px); padding: 11px 10px 12px 12px;
  display: grid; grid-template-columns: 22px minmax(0, 1fr) 26px; gap: 2px 10px; align-items: center;
  background: var(--rdm-metal); border: 1px solid var(--rdm-edge); border-radius: 10px;
  box-shadow: var(--rdm-lip), 0 16px 40px rgb(0 0 0 / 55%); animation: rdm-note 0.22s cubic-bezier(0.2, 0.8, 0.2, 1);
}
@keyframes rdm-note { from { opacity: 0; transform: translateY(-10px); } }
.note .crab { width: 22px; height: 22px; }
.note .heading { font-weight: 600; }
.note .rest { grid-column: 2 / -1; min-width: 0; }
.note .file { margin: 0; color: var(--rdm-text); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.note .line { color: var(--rdm-muted); overflow-wrap: anywhere; }
.note .open { margin-top: 6px; color: var(--rdm-text); text-decoration: underline; text-underline-offset: 3px; }
.note .open:hover { color: var(--rdm-chrome-hi); }
.note.problem { border-color: var(--rdm-red); }
@media (prefers-reduced-motion: reduce) { .note { animation: none; } }
@media (forced-colors: active) { .note { border: 1px solid CanvasText; } }
`;

  let host = null;
  let timer = 0;

  function el(tag, className, text) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined) node.textContent = text;
    return node;
  }

  function button(className, text, label, act) {
    const node = el('button', className, text);
    node.type = 'button';
    if (label) node.setAttribute('aria-label', label);
    node.addEventListener('click', (event) => {
      if (event.isTrusted) act(); // never a click the page made up
    });
    return node;
  }

  function close() {
    clearTimeout(timer);
    host?.remove();
    host = null;
  }

  // Commands in backticks become chips.
  function lineOf(text) {
    const line = el('div', 'line');
    text.split('`').forEach((part, i) => line.append(i % 2 ? el('code', '', part) : part));
    return line;
  }

  function openRustdm() {
    close();
    // Fails only for a note left over from before the extension was updated.
    try {
      void chrome.runtime.sendMessage({ type: 'open_rustdm' }).catch(() => {});
    } catch {
      // Nothing to open it with.
    }
  }

  function noteOf({ title, file, line, problem }) {
    const note = el('div', problem ? 'note problem' : 'note');
    note.setAttribute('role', problem ? 'alert' : 'status');
    const icon = new DOMParser().parseFromString(crab, 'image/svg+xml').documentElement;
    icon.setAttribute('class', 'crab');
    icon.setAttribute('aria-hidden', 'true');
    const rest = el('div', 'rest');
    if (file) {
      const name = el('div', 'file', file);
      name.title = file;
      rest.append(name);
    }
    if (line) rest.append(lineOf(line));
    if (!problem) rest.append(button('open', 'Open rustdm', '', openRustdm));
    note.append(icon, el('div', 'heading', title), button('x', '✕', 'Close', close), rest);
    return note;
  }

  function show(message) {
    close();
    host = document.createElement('div');
    for (const [name, value] of [['all', 'initial'], ['position', 'fixed'], ['inset', '0 auto auto 0'], ['width', '0'], ['height', '0'], ['z-index', '2147483647']]) {
      host.style.setProperty(name, value, 'important');
    }
    const shadow = host.attachShadow({ mode: 'closed' });
    const sheet = new CSSStyleSheet();
    sheet.replaceSync(metalCss + css);
    shadow.adoptedStyleSheets = [sheet];
    const layer = el('div', 'layer');
    const note = noteOf(message);
    // It stays while it is pointed at or used.
    const leave = () => {
      clearTimeout(timer);
      timer = setTimeout(close, message.problem ? PROBLEM_MS : SHOWN_MS);
    };
    const stay = () => clearTimeout(timer);
    note.addEventListener('mouseenter', stay);
    note.addEventListener('mouseleave', leave);
    note.addEventListener('focusin', stay);
    note.addEventListener('focusout', leave);
    layer.append(note);
    shadow.append(layer);
    document.documentElement.append(host);
    leave();
  }

  globalThis.rdmNote = Object.freeze({ show });
})();
