import assert from 'node:assert/strict';
import test from 'node:test';
import { MAX_SEEN_LINKS, readLinks, seenPage } from '../lib/seen.js';

test('web links are sent once each with tidy words and the title', () => {
  const sent = seenPage({
    title: ' Big Game links ',
    links: [
      { url: 'https://h.example/f/1#Game.part01.rar', text: '  part\n 1 ' },
      { url: 'https://h.example/f/1#Game.part01.rar', text: 'again' },
      { url: 'javascript:void(0)', text: 'Menu' },
      { url: 'mailto:a@b.example', text: 'Mail' },
      { url: 'https://h.example/f/2#Game.part02.rar' },
    ],
  });
  assert.deepEqual(sent, {
    title: 'Big Game links',
    links: [
      { url: 'https://h.example/f/1#Game.part01.rar', text: 'part 1' },
      { url: 'https://h.example/f/2#Game.part02.rar', text: '' },
    ],
  });
});

test('a page with no web links, or nothing read, sends nothing extra', () => {
  assert.deepEqual(seenPage({ title: 'x', links: [{ url: 'chrome://settings' }] }), {});
  assert.deepEqual(seenPage(undefined), {});
  assert.deepEqual(seenPage({ links: 'not a list' }), {});
});

test('at most the limit is sent, and the message stays under 1 MiB', () => {
  const many = Array.from({ length: MAX_SEEN_LINKS + 10 }, (_, n) => ({ url: `https://a.example/f${n}.zip`, text: '' }));
  assert.equal(seenPage({ links: many }).links.length, MAX_SEEN_LINKS);
  const long = Array.from({ length: 900 }, (_, n) => ({ url: `https://a.example/${n}/${'x'.repeat(3000)}`, text: 'y'.repeat(500) }));
  const sent = seenPage({ links: long });
  assert.ok(JSON.stringify(sent).length < 1024 * 1024, 'fits one native message');
  assert.ok(sent.links.length < 900);
});

test('a link only in the site menu is marked; one also in the text is not', () => {
  const sent = seenPage({
    links: [
      { url: 'https://a.example/downloads', text: 'Downloads', menu: true },
      { url: 'https://a.example/app.zip', text: 'App', menu: true },
      { url: 'https://a.example/app.zip', text: 'Get the app', menu: false },
      { url: 'https://a.example/app.zip', text: 'App', menu: true },
    ],
  });
  assert.deepEqual(sent.links, [
    { url: 'https://a.example/downloads', text: 'Downloads', menu: true },
    { url: 'https://a.example/app.zip', text: 'Get the app' },
  ]);
});

test('the page reader tells menu links from the rest', () => {
  const link = (href, inside) => ({
    href,
    innerText: href,
    closest: (selector) => (selector.split(',').map((s) => s.trim()).includes(inside) ? {} : null),
  });
  globalThis.document = {
    title: 'T',
    querySelectorAll: () => [link('a', 'nav'), link('b', 'footer'), link('c', 'main'), link('d', undefined)],
  };
  try {
    assert.deepEqual(readLinks().links.map((l) => l.menu), [true, true, false, false]);
  } finally {
    delete globalThis.document;
  }
});
