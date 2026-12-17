import assert from 'node:assert/strict';
import test from 'node:test';
import {
  MAX_OFF_SITES,
  UNTIL_RESTART,
  fromOffSite,
  isPaused,
  pauseEnd,
  pausedText,
  siteOf,
  withSiteOff,
  withSiteOn,
} from '../lib/catching.js';
import { shouldTakeOver } from '../lib/takeover.js';

const NOW = 1_000_000;

test('a site is its host name without www, and only for web pages', () => {
  assert.equal(siteOf('https://www.Example.com/a?b'), 'example.com');
  assert.equal(siteOf('http://files.example.org:8080/x'), 'files.example.org');
  assert.equal(siteOf('chrome://extensions'), '');
  assert.equal(siteOf('not a link'), '');
  assert.equal(siteOf(undefined), '');
});

test('sites go on and off the list once, newest last, up to the limit', () => {
  let sites = withSiteOff([], 'a.com');
  sites = withSiteOff(sites, 'b.com');
  sites = withSiteOff(sites, 'a.com');
  assert.deepEqual(sites, ['b.com', 'a.com']);
  assert.deepEqual(withSiteOn(sites, 'b.com'), ['a.com']);
  assert.deepEqual(withSiteOff('junk', ''), []);
  const many = Array.from({ length: MAX_OFF_SITES }, (_, i) => `s${i}.com`);
  const capped = withSiteOff(many, 'new.com');
  assert.equal(capped.length, MAX_OFF_SITES);
  assert.equal(capped.at(-1), 'new.com');
  assert.ok(!capped.includes('s0.com'));
});

test('a download is from an off site by its page or its own site', () => {
  const off = ['mirror.example'];
  assert.ok(fromOffSite({ referrer: 'https://www.mirror.example/post', url: 'https://cdn.net/x' }, off));
  assert.ok(fromOffSite({ referrer: '', url: 'https://mirror.example/x.zip' }, off));
  assert.ok(!fromOffSite({ referrer: 'https://other.example/', url: 'https://cdn.net/x' }, off));
  assert.ok(!fromOffSite({ url: 'https://mirror.example/x' }, []));
});

test('pauses end after their time, or with the browser', () => {
  assert.equal(pauseEnd('15m', NOW), NOW + 15 * 60_000);
  assert.equal(pauseEnd('1h', NOW), NOW + 60 * 60_000);
  assert.equal(pauseEnd('restart', NOW), UNTIL_RESTART);
  assert.throws(() => pauseEnd('forever', NOW));
  assert.ok(isPaused(NOW + 1, NOW));
  assert.ok(!isPaused(NOW, NOW));
  assert.ok(!isPaused(undefined, NOW));
  assert.equal(pausedText(UNTIL_RESTART, () => 'x'), 'Catching is paused until the browser restarts');
  assert.equal(pausedText(NOW, () => '15:30'), 'Catching is paused until 15:30');
});

test('a paused or off-site download stays with the browser', () => {
  const item = {
    url: 'https://cdn.example.com/x.zip',
    referrer: 'https://www.site.example/page',
    mime: 'application/zip',
    totalBytes: 50 * 1024 * 1024,
    incognito: false,
  };
  const on = { enabled: true, granted: true };
  const decide = (settings) => shouldTakeOver(item, { ...on, ...settings }, new Map(), NOW).reason;
  assert.equal(decide({}), 'take');
  assert.equal(decide({ pausedUntil: NOW + 1000 }), 'paused');
  assert.equal(decide({ pausedUntil: NOW - 1 }), 'take');
  assert.equal(decide({ offSites: ['site.example'] }), 'site-off');
  assert.equal(decide({ offSites: ['elsewhere.example'] }), 'take');
});

test('each download reads as its progress, or its state in words', async () => {
  const { downloadLine } = await import('../lib/catching.js');
  const size = (n) => `${n} B`;
  assert.equal(downloadLine({ status: 'active', progress: 0.427, speed_bps: 900 }, size), '42% · 900 B/s');
  assert.equal(downloadLine({ status: 'active' }, size), 'starting');
  assert.equal(downloadLine({ status: 'paused', progress: 0.5 }, size), '50% · paused');
  assert.equal(downloadLine({ status: 'waiting' }, size), 'waiting for you in rustdm');
});
