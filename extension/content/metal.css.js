// rustdm's metal look for the bar, the card and the panel: gunmetal surfaces
// with a light top edge, chrome for the main action, metal beads for "all
// good", and red only for problems. Classic script: sets globalThis.rdmMetal.
'use strict';

(() => {
  const palette = Object.freeze({
    SURFACE_TOP: '#272727',
    SURFACE: '#161616',
    RAISED: '#1f1f1f',
    HOVER: '#292929',
    TRACK: '#3a3a3a',
    TEXT: '#f2f2f2',
    MUTED: '#a8a8a8',
    FAINT: '#8a8a8a',
    CHROME_HI: '#fafafa',
    CHROME_MID: '#d8d8d8',
    CHROME_LOW: '#a8a8a8',
    CHROME_END: '#d0d0d0',
    INK: '#111111',
    KNOB: '#1a1a1a',
    FOCUS: '#e6e6e6',
    RED: '#ec6a5e',
    RED_HI: '#ffc2bb',
    RED_LOW: '#8f2a22',
    WELL_TOP: '#111111',
    WELL_BOTTOM: '#1c1c1c',
    BEAD_HI: '#ffffff',
    BEAD_MID: '#d4d4d4',
    BEAD_LOW: '#7a7a7a',
  });

  /** SURFACE_TOP -> --rdm-surface-top */
  const property = (name) => `--rdm-${name.toLowerCase().replaceAll('_', '-')}`;
  const properties = Object.entries(palette)
    .map(([name, value]) => `  ${property(name)}: ${value};`)
    .join('\n');

  const css = `
:host {
  all: initial;
${properties}
  --rdm-ui: system-ui, "Segoe UI", sans-serif;
  --rdm-mono: ui-monospace, "Cascadia Mono", Consolas, monospace;
  --rdm-metal: linear-gradient(180deg, var(--rdm-surface-top) 0%, var(--rdm-surface) 100%);
  --rdm-edge: rgb(255 255 255 / 13%);
  --rdm-lip: inset 0 1px 0 rgb(255 255 255 / 10%);
}
* { box-sizing: border-box; margin: 0; font: inherit; color: inherit; }
.layer { position: fixed; inset: 0 auto auto 0; font: 13px/1.4 var(--rdm-ui); color: var(--rdm-text); }
button { all: unset; box-sizing: border-box; cursor: pointer; font: inherit; color: inherit; }
button:focus-visible { outline: 2px solid var(--rdm-focus); outline-offset: 1px; }
.bar {
  position: fixed; display: flex; align-items: center; gap: 2px; height: 36px; padding: 0 3px;
  background: var(--rdm-metal); border: 1px solid var(--rdm-edge); border-radius: 10px;
  box-shadow: var(--rdm-lip), 0 6px 20px rgb(0 0 0 / 45%);
  white-space: nowrap; user-select: none; transform-origin: top right;
  animation: rdm-in 0.2s cubic-bezier(0.2, 0.8, 0.2, 1);
}
.bar.left { flex-direction: row-reverse; transform-origin: top left; }
.bar.leaving { animation: rdm-out 0.16s ease forwards; pointer-events: none; }
@keyframes rdm-in { from { opacity: 0; transform: scale(0.9); } }
@keyframes rdm-out { to { opacity: 0; transform: scale(0.9); } }
.bar svg { display: block; flex: none; }
.bar > .crab { width: 26px; height: 26px; margin: 0 2px; }
.bar .reveal {
  display: flex; align-items: center; gap: 2px; padding: 3px 0; max-width: 0; overflow: hidden;
  opacity: 0; transform: translateX(10px);
  transition: max-width 0.24s cubic-bezier(0.2, 0.8, 0.2, 1) 0.06s, opacity 0.08s ease, transform 0.12s ease;
}
.bar.left .reveal { flex-direction: row-reverse; transform: translateX(-10px); }
.bar.open .reveal {
  max-width: 240px; opacity: 1; transform: none;
  transition: max-width 0.28s cubic-bezier(0.2, 0.8, 0.2, 1), opacity 0.2s ease 0.1s, transform 0.26s cubic-bezier(0.2, 0.8, 0.2, 1) 0.08s;
}
.bar .go, .confirm .go {
  position: relative; overflow: hidden; isolation: isolate;
  display: flex; align-items: center; gap: 6px; height: 26px; margin: 0 2px; padding: 0 12px; border-radius: 6px;
  background: linear-gradient(180deg, var(--rdm-chrome-hi) 0%, var(--rdm-chrome-mid) 46%, var(--rdm-chrome-low) 54%, var(--rdm-chrome-end) 100%);
  color: var(--rdm-ink); font-weight: 600;
  box-shadow: inset 0 1px 0 var(--rdm-bead-hi), 0 1px 2px rgb(0 0 0 / 60%);
  transition: box-shadow 0.16s ease, filter 0.16s ease, transform 0.08s ease;
}
.bar .go::after, .confirm .go::after {
  content: ""; position: absolute; top: 0; bottom: 0; left: -70%; width: 45%; pointer-events: none; opacity: 0;
  background: linear-gradient(100deg, rgb(255 255 255 / 0%), rgb(255 255 255 / 90%), rgb(255 255 255 / 0%)); transform: skewX(-20deg);
}
.bar .go:hover, .bar .go:focus-visible, .confirm .go:hover, .confirm .go:focus-visible {
  outline: none; filter: brightness(1.08);
  box-shadow: inset 0 1px 0 var(--rdm-bead-hi), inset 0 0 7px rgb(255 255 255 / 95%), 0 0 0 1px rgb(255 255 255 / 80%);
}
.bar .go:hover::after, .confirm .go:hover::after { animation: rdm-shine 0.55s ease-out; }
@keyframes rdm-shine { from { left: -70%; opacity: 1; } to { left: 130%; opacity: 0; } }
.bar .go:active, .confirm .go:active {
  transform: translateY(1px); filter: brightness(0.94);
  box-shadow: inset 0 1px 3px rgb(0 0 0 / 35%), 0 0 0 1px rgb(255 255 255 / 50%);
}
.bar .go .label, .confirm .go .label { display: block; line-height: 1; text-box: trim-both cap alphabetic; }
.bar .sep { width: 1px; height: 16px; margin: 0 3px; background: rgb(255 255 255 / 12%); }
.x { display: grid; place-items: center; width: 26px; height: 26px; flex: none; border-radius: 6px; color: var(--rdm-muted); }
.x:hover, .x[aria-expanded="true"] { color: var(--rdm-text); background: var(--rdm-hover); }
.x svg { width: 10px; height: 10px; }
.bar .menu {
  position: absolute; top: calc(100% + 6px); right: 0; animation: rdm-in 0.14s ease; display: flex; flex-direction: column; min-width: 184px; padding: 4px;
  background: var(--rdm-raised); border: 1px solid var(--rdm-edge); border-radius: 8px; box-shadow: 0 10px 28px rgb(0 0 0 / 50%);
}
.bar.left .menu { right: auto; left: 0; }
.bar .menu .item { display: flex; align-items: center; width: 100%; min-height: 30px; padding: 0 10px; border-radius: 6px; color: var(--rdm-text); white-space: nowrap; }
.bar .menu .item:hover, .bar .menu .item:focus-visible { background: var(--rdm-hover); }
.card {
  position: fixed; width: 312px; max-height: min(440px, calc(100vh - 16px)); display: flex; flex-direction: column;
  background: var(--rdm-metal); border: 1px solid var(--rdm-edge); border-radius: 10px;
  box-shadow: var(--rdm-lip), 0 16px 40px rgb(0 0 0 / 55%); overflow: hidden;
}
.head { display: flex; align-items: center; gap: 8px; padding: 9px 8px 0 12px; }
.head .crab { width: 18px; height: 18px; flex: none; }
.name { flex: 1; font-weight: 700; letter-spacing: 0.01em; }
.title {
  padding: 6px 12px 0; font-size: 14px; font-weight: 600; line-height: 1.3; overflow-wrap: anywhere;
  display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden;
}
.body { padding: 4px 12px 12px; overflow-y: auto; }
.duration { padding: 2px 0 8px; color: var(--rdm-muted); font-variant-numeric: tabular-nums; }
.rows { display: flex; flex-direction: column; gap: 2px; margin: 0 -6px; }
.row {
  display: grid; grid-template-columns: minmax(0, 1fr) 48px 100px; gap: 8px; align-items: center; min-height: 32px; padding: 0 10px;
  border-radius: 6px; text-align: left; font-variant-numeric: tabular-nums;
}
.row:hover, .row:focus-visible { background: var(--rdm-hover); }
.row.default { background: linear-gradient(90deg, rgb(255 255 255 / 12%), rgb(255 255 255 / 4%)); box-shadow: inset 2px 0 0 var(--rdm-focus); }
.row.default .label { font-weight: 600; }
.row .marker { display: none; }
.row .container, .row .size { color: var(--rdm-muted); }
.row .size { text-align: right; white-space: nowrap; }
.row[aria-disabled="true"] { cursor: default; opacity: 0.6; }
.message { display: flex; align-items: flex-start; gap: 8px; padding-top: 8px; }
.message .text { min-width: 0; overflow-wrap: anywhere; }
.looking { align-items: center; color: var(--rdm-muted); }
.dots { display: flex; align-items: center; gap: 3px; height: 10px; flex: none; }
.dots span { width: 5px; height: 5px; border-radius: 50%; background: var(--rdm-focus); animation: rdm-dot 1.1s ease-in-out infinite; }
.dots span:nth-child(2) { animation-delay: 0.15s; }
.dots span:nth-child(3) { animation-delay: 0.3s; }
@keyframes rdm-dot { 0%, 70%, 100% { opacity: 0.25; transform: translateY(0); } 35% { opacity: 1; transform: translateY(-3px); } }
@keyframes rdm-pulse { 0%, 70%, 100% { opacity: 0.25; } 35% { opacity: 1; } }
.bead {
  width: 8px; height: 8px; margin-top: 6px; border-radius: 50%; flex: none;
  background: radial-gradient(circle at 35% 30%, var(--rdm-bead-hi) 0%, var(--rdm-bead-mid) 45%, var(--rdm-bead-low) 100%);
  box-shadow: 0 0 6px rgb(255 255 255 / 35%);
}
.bead.red {
  width: 9px; height: 9px; margin-top: 5px;
  background: radial-gradient(circle at 35% 30%, var(--rdm-red-hi) 0%, var(--rdm-red) 45%, var(--rdm-red-low) 100%);
  box-shadow: 0 0 6px rgb(236 106 94 / 45%), inset 0 -1px 1px rgb(0 0 0 / 35%);
}
.well {
  margin-top: 8px; padding: 9px 11px; border-radius: 7px;
  background: linear-gradient(180deg, var(--rdm-well-top) 0%, var(--rdm-well-bottom) 100%);
  border: 1px solid rgb(0 0 0 / 60%); box-shadow: inset 0 2px 4px rgb(0 0 0 / 70%), 0 1px 0 rgb(255 255 255 / 8%);
}
.file { display: block; margin-top: 2px; color: var(--rdm-muted); overflow-wrap: anywhere; }
.confirm { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: 2px 12px; align-items: center; padding-top: 10px; }
.confirm .name { font-weight: 600; overflow-wrap: anywhere; }
.confirm .meta { color: var(--rdm-muted); font-variant-numeric: tabular-nums; }
.confirm .go { grid-column: 2; grid-row: 1 / span 2; margin: 0; }
code { padding: 1px 5px; border-radius: 4px; background: rgb(255 255 255 / 8%); font: 12px var(--rdm-mono); color: var(--rdm-text); white-space: nowrap; }
.foot { border-top: 1px solid rgb(255 255 255 / 8%); padding: 8px 12px; }
.toggle { color: var(--rdm-muted); }
.toggle:hover { color: var(--rdm-text); }
.others { display: flex; flex-direction: column; gap: 2px; padding-top: 4px; }
.other { padding: 5px 8px; border-radius: 6px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--rdm-muted); }
.other:hover, .other:focus-visible { background: var(--rdm-hover); color: var(--rdm-text); }
[hidden] { display: none !important; }
@media (prefers-reduced-motion: reduce) {
  .bar, .bar.leaving, .bar .menu { animation: none; }
  .bar .reveal, .bar.open .reveal { transition: none; transform: none; }
  .bar .go::after, .confirm .go::after { display: none; }
  .dots span { animation-name: rdm-pulse; animation-duration: 2.2s; }
}
@media (forced-colors: active) {
  .bar, .card, .bar .menu, .well { border: 1px solid CanvasText; }
  .bar .go, .confirm .go { border: 1px solid ButtonText; }
  .row.default { outline: 2px solid Highlight; }
  .bead { forced-color-adjust: none; background: CanvasText; }
}
`;

  // assets/icon/rustdm-small.svg, inlined so no extension file is ever loaded
  // by a page (test/metal.test.js checks it is the same file).
  const crab = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 256 256\" width=\"256\" height=\"256\">\n  <!-- rustdm icon, small (16-24 px and the extension bar): the same drawing as rustdm.svg. -->\n  <defs>\n    <linearGradient id=\"chrome\" x1=\"0\" y1=\"0\" x2=\"0\" y2=\"1\"><stop offset=\"0\" stop-color=\"#ffffff\"/><stop offset=\".36\" stop-color=\"#d9d9d9\"/><stop offset=\".5\" stop-color=\"#8f8f8f\"/><stop offset=\".64\" stop-color=\"#c9c9c9\"/><stop offset=\"1\" stop-color=\"#777777\"/></linearGradient>\n    <linearGradient id=\"steel\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"1\"><stop offset=\"0\" stop-color=\"#ececec\"/><stop offset=\".55\" stop-color=\"#a6a6a6\"/><stop offset=\"1\" stop-color=\"#666666\"/></linearGradient>\n    <linearGradient id=\"engrave\" x1=\"0\" y1=\"0\" x2=\"0\" y2=\"1\"><stop offset=\"0\" stop-color=\"#2c2c2c\"/><stop offset=\"1\" stop-color=\"#060606\"/></linearGradient>\n    <linearGradient id=\"gun\" x1=\"0\" y1=\"0\" x2=\"0\" y2=\"1\"><stop offset=\"0\" stop-color=\"#3b3b3b\"/><stop offset=\"1\" stop-color=\"#101010\"/></linearGradient>\n  </defs>\n  <rect x=\"6\" y=\"6\" width=\"244\" height=\"244\" rx=\"58\" fill=\"url(#gun)\"/><rect x=\"9\" y=\"9\" width=\"238\" height=\"238\" rx=\"55\" fill=\"none\" stroke=\"url(#chrome)\" stroke-width=\"5\"/>\n  <g transform=\"translate(25.6 34.8) scale(.8)\"><g stroke=\"url(#steel)\" stroke-width=\"14\" stroke-linecap=\"round\"><path d=\"M104 90 L96 52\"/><path d=\"M152 90 L160 52\"/></g><path d=\"M24 152 C24 102 72 80 128 80 C184 80 232 102 232 152 C232 196 186 218 128 218 C70 218 24 196 24 152 Z\" fill=\"url(#chrome)\" stroke=\"#4a4a4a\" stroke-width=\"3\"/><path d=\"M109 104 H147 V146 H174 L128 200 L82 146 H109 Z\" fill=\"#ffffff\" opacity=\".75\" transform=\"translate(0 4)\" stroke=\"#ffffff\" stroke-width=\"6\" stroke-linejoin=\"round\"/>\n  <path d=\"M109 104 H147 V146 H174 L128 200 L82 146 H109 Z\" fill=\"url(#engrave)\" stroke=\"url(#engrave)\" stroke-width=\"6\" stroke-linejoin=\"round\"/><circle cx=\"94\" cy=\"40\" r=\"25\" fill=\"url(#steel)\" stroke=\"#4a4a4a\" stroke-width=\"3\"/><circle cx=\"162\" cy=\"40\" r=\"25\" fill=\"url(#steel)\" stroke=\"#4a4a4a\" stroke-width=\"3\"/><circle cx=\"94\" cy=\"40\" r=\"19\" fill=\"#0b0b0b\"/><circle cx=\"162\" cy=\"40\" r=\"19\" fill=\"#0b0b0b\"/><circle cx=\"87\" cy=\"32\" r=\"7\" fill=\"#fff\"/><circle cx=\"155\" cy=\"32\" r=\"7\" fill=\"#fff\"/></g>\n</svg>\n";

  globalThis.rdmMetal = Object.freeze({ palette, css, crab });
})();
