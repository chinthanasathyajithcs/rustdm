import assert from 'node:assert/strict';
import test from 'node:test';
import { PARTS_AT_ONCE, pageKey, partsLine, recordFor, wantFor, withRecord, withoutTab } from '../lib/parts.js';

const records = [
  { tabId: 11, list: 'parts_1', page: 'https://h.example/f/1' },
  { tabId: 12, list: 'parts_1', page: 'https://h.example/f/2' },
];

test('a page is its address without the #', () => {
  assert.equal(pageKey('https://h.example/f/1#Game.part01.rar'), 'https://h.example/f/1');
  assert.equal(pageKey('not a link'), '');
});

test('a few tabs at a time for each list', () => {
  assert.equal(wantFor([], 'parts_1'), PARTS_AT_ONCE);
  assert.equal(wantFor(records, 'parts_1'), PARTS_AT_ONCE - 2);
  assert.equal(wantFor(records, 'parts_2'), PARTS_AT_ONCE);
});

test('a download comes from the tab its Referer names, else the active part tab', () => {
  assert.equal(recordFor(records, 'https://h.example/f/2#x', 99).tabId, 12);
  assert.equal(recordFor(records, '', 11).tabId, 11, 'no Referer: the tab in front');
  assert.equal(recordFor(records, 'https://other.example/', 11).tabId, 11);
  assert.equal(recordFor(records, 'https://other.example/', 99), null, 'not from a part tab');
});

test('records are replaced, not changed', () => {
  const added = withRecord(records, { tabId: 13, list: 'parts_1', page: 'https://h.example/f/3' });
  assert.equal(added.length, 3);
  assert.equal(records.length, 2);
  assert.deepEqual(withoutTab(added, 11).map((r) => r.tabId), [12, 13]);
});

test('progress in words', () => {
  assert.equal(partsLine({ caught: 23, total: 76 }), '23 of 76 caught');
});
