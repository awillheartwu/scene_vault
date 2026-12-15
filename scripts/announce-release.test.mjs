import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { test } from 'node:test';

const release = 'https://example.com/releases/tag/v1.0.22';
const mock = `
  globalThis.fetch = async (url, options) => {
    if (url !== process.env.DISCORD_PUBLISH_URL + '/api/publish/releases'
        || options.headers.Authorization !== 'Bearer mock-token') throw Error('Unexpected request');
    return new Response('{}');
  };
  import('./scripts/announce-release.mjs');
`;

function announce(base, args = [], publicUrl = release) {
  return spawnSync(process.execPath, ['-e', mock, '--', '--version', '1.0.22',
    '--published-at', '2026-11-20T00:00:00Z', ...args], {
    cwd: new URL('../', import.meta.url),
    encoding: 'utf8',
    env: { DISCORD_PUBLISH_URL: base, DISCORD_PUBLISH_TOKEN: 'mock-token', PUBLIC_WEB_URL: publicUrl },
  });
}

test('rejects insecure publish endpoints before preview or POST without exposing credentials', () => {
  for (const base of ['http://example.com', 'http://localhost.example.com', 'http://127.1']) {
    for (const args of [[], ['--dry-run']]) {
      const result = announce(base, args);
      assert.equal(result.status, 1);
      assert.match(result.stderr, /requires HTTPS/);
      assert.doesNotMatch(result.stdout + result.stderr, /mock-token/);
    }
  }
});

test('allows HTTPS, loopback, private LAN IPv4 HTTP, and explicit --allow-insecure-http', () => {
  for (const base of [
    'https://example.com',
    'http://localhost:8080/dev',
    'http://127.0.0.1:8080/dev',
    'http://[::1]:8080/dev',
    'http://192.168.0.2:8080/dev',
    'http://10.0.0.2:8080',
    'http://172.16.0.2:8080',
  ]) {
    const result = announce(base);
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /Published/);
  }
  const optedIn = announce('http://nas.local:8080', ['--allow-insecure-http']);
  assert.equal(optedIn.status, 0, optedIn.stderr);
  assert.match(optedIn.stdout, /Published/);
});

test('rejects query and fragment delimiters in explicit and configured public links', () => {
  for (const suffix of ['?signature=fixture', '#fragment', '?', '#']) {
    for (const result of [
      announce('https://example.com', ['--dry-run', '--release-url', release + suffix]),
      announce('https://example.com', ['--dry-run'], release + suffix),
    ]) {
      assert.equal(result.status, 1);
      assert.match(result.stderr, /query or fragment/);
      assert.equal(result.stdout, '');
    }
  }
});

test('rejects GitHub publish endpoints with a trailing DNS root dot', () => {
  for (const base of ['https://github.com.', 'https://api.github.com.']) {
    for (const args of [[], ['--dry-run']]) {
      const result = announce(base, args);
      assert.equal(result.status, 1);
      assert.match(result.stderr, /must not point to GitHub/);
      assert.doesNotMatch(result.stdout + result.stderr, /mock-token/);
    }
  }
});
