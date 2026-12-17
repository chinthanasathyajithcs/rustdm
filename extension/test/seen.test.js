import assert from 'node:assert/strict';
import test from 'node:test';
import { MAX_SEEN_LINKS, seenPage } from '../lib/seen.js';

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
