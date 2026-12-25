// The metal look for the bar, the card and the panel (content/metal.css.js).
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import vm from 'node:vm';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8');
const context = {};
vm.runInNewContext(read('../content/metal.css.js'), context);
const metal = context.rdmMetal;

const PALETTE = {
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
};
const OLD_EMBER = ['#e5a04f', '#201c18', '#9cbf78', '#e05a4f'];
const hexes = (text) => [...text.matchAll(/#[0-9a-f]{3,8}\b/gi)].map(([hex]) => hex.toLowerCase());
// The body of the first rule whose selector list contains `selector`.
function rule(css, selector) {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const match = css.match(new RegExp(`(?:^|[}\\n,])\\s*${escaped}\\s*(?:,[^{]*)?\\{([^}]*)\\}`));
  assert.ok(match, `a rule for ${selector}`);
  return match[1];
}

test('the palette is the metal palette', () => {
  assert.deepEqual({ ...metal.palette }, PALETTE);
});

test('the css uses only palette colours, and no Ember ones', () => {
  const allowed = new Set(Object.values(PALETTE));
  for (const hex of hexes(metal.css)) assert.ok(allowed.has(hex), `${hex} is not a metal colour`);
  for (const old of OLD_EMBER) assert.ok(!metal.css.toLowerCase().includes(old), `${old} is gone`);
});

test('the note on the page brings no colours of its own', () => {
  assert.deepEqual(hexes(read('../content/note.js')), []);
});

test('every palette colour is a custom property', () => {
  for (const [name, value] of Object.entries(PALETTE)) {
    assert.ok(metal.css.includes(`--rdm-${name.toLowerCase().replaceAll('_', '-')}: ${value};`), name);
  }
});

test('the css fetches nothing', () => {
  assert.doesNotMatch(metal.css, /url\(|@import|@font-face/);
});

test('the crab is the small icon', () => {
  assert.equal(metal.crab, read('../../assets/icon/rustdm-small.svg'));
});

test('the Download button is chrome, and the bar and card stand out on any page', () => {
  assert.match(rule(metal.css, '.bar .go'), /linear-gradient/);
  assert.match(rule(metal.css, '.bar'), /box-shadow/);
  assert.match(rule(metal.css, '.card'), /box-shadow/);
  assert.doesNotMatch(rule(metal.css, '.bar'), /opacity/);
});

test('problems sit in a recessed well with a red bead, never on a red background', () => {
  assert.match(rule(metal.css, '.well'), /inset/);
  assert.match(rule(metal.css, '.bead.red'), /var\(--rdm-red\)/);
  assert.doesNotMatch(metal.css, /rgb\(236 106 94 \/ \d+%\)\s*;?\s*\n?\s*}/);
  assert.doesNotMatch(rule(metal.css, '.well'), /--rdm-red/);
});

test('high contrast keeps borders', () => {
  assert.match(metal.css, /@media \(forced-colors: active\)/);
});

test('the panel loads the metal sheet and the new icon', () => {
  const panel = read('../panel.html');
  assert.match(panel, /<script src="content\/metal\.css\.js"><\/script>/);
  assert.match(panel, /src="icons\/icon32\.png"/);
  assert.doesNotMatch(panel, /ember|class="badge"/i);
});

test('the panel uses only metal colours, with chrome switches', () => {
  const panel = read('../panel.html');
  const allowed = new Set(Object.values(PALETTE));
  for (const hex of hexes(panel)) assert.ok(allowed.has(hex), `${hex} in panel.html`);
  assert.match(rule(panel, '.sw:checked'), /linear-gradient/);
  assert.match(panel, /@media \(forced-colors: active\)/);
});

test('the toolbar badge is grey when all is well, red for a problem', () => {
  const feedback = read('../lib/feedback.js');
  assert.match(feedback, /const OK = '#4d4d4d';/);
  assert.doesNotMatch(feedback, /#1a7f37|GREEN/);
});

// The bar is a steel tile; pointing at it slides out ✕ and Download (the
// "rustdm video button" mockup, option A).
test('at rest the tile shows alone: the slide-out takes no room', () => {
  assert.match(rule(metal.css, '.bar .reveal'), /max-width:\s*0/);
  assert.match(rule(metal.css, '.bar .reveal'), /overflow:\s*hidden/);
  assert.match(rule(metal.css, '.bar.open .reveal'), /max-width:\s*\d{3}px/);
  assert.doesNotMatch(metal.css, /visibility:\s*hidden/, 'nothing keeps an empty slot');
});

test('the bar fades in, and the slide-out moves only when motion is welcome', () => {
  assert.match(rule(metal.css, '.bar'), /animation:\s*rdm-in/);
  assert.match(metal.css, /@keyframes rdm-in/);
  assert.match(rule(metal.css, '.bar .reveal'), /transition:/);
  const quiet = metal.css.slice(metal.css.indexOf('@media (prefers-reduced-motion: reduce)'));
  assert.match(quiet, /\.bar \.reveal[^{]*\{[^}]*transition:\s*none/);
});

test('Download lights itself, not the bar around it', () => {
  const go = rule(metal.css, '.bar .go');
  assert.match(go, /position:\s*relative/);
  assert.match(go, /overflow:\s*hidden/, 'the shine stays inside the button');
  const lit = rule(metal.css, '.bar .go:hover');
  assert.match(lit, /inset 0 0 7px/);
  assert.match(lit, /0 0 0 1px/);
  for (const shadow of lit.match(/box-shadow:([^;]*)/)[1].split(/,(?![^(]*\))/)) {
    const outerBlur = !shadow.includes('inset') && /^0 0 [1-9]\d*px/.test(shadow.trim());
    assert.ok(!outerBlur, `no glow outside the button: ${shadow}`);
  }
  assert.match(metal.css, /\.bar \.go::after/);
  assert.match(metal.css, /@keyframes rdm-shine/);
});

test('the looking dots ripple', () => {
  assert.match(rule(metal.css, '.dots span'), /animation:\s*rdm-dot/);
  assert.match(metal.css, /@keyframes rdm-dot/);
  assert.match(metal.css, /\.dots span:nth-child\(2\)\s*\{[^}]*animation-delay/);
});

test('the text, the arrow and the ✕ share one centre line', () => {
  assert.match(rule(metal.css, '.bar .go .label'), /text-box:\s*trim-both cap alphabetic/);
  assert.match(rule(metal.css, '.bar svg'), /display:\s*block/);
});

test('in the left corner the bar opens the other way', () => {
  assert.match(rule(metal.css, '.bar.left'), /flex-direction:\s*row-reverse/);
  assert.match(rule(metal.css, '.bar.left .reveal'), /flex-direction:\s*row-reverse/);
});

test('a plain file card has a Download button in chrome', () => {
  assert.match(rule(metal.css, '.confirm .go'), /linear-gradient/);
});
