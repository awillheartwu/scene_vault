#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import { readFile } from 'node:fs/promises';
import { parseArgs } from 'node:util';

const ENV_KEYS = new Set([
  'PUBLIC_WEB_URL',
  'DISCORD_PUBLISH_URL',
  'DISCORD_PUBLISH_TOKEN',
  'RELEASE_PUBLISH_URL',
  'RELEASE_PUBLISH_TOKEN',
]);
const loadedSecrets = new Set();

// Sanitize every output channel, including errors and user-supplied overrides.
function redact(value) {
  let text = String(value);
  for (const secret of [process.env.DISCORD_PUBLISH_TOKEN, process.env.RELEASE_PUBLISH_TOKEN, ...loadedSecrets]) {
    if (secret) text = text.replaceAll(secret, '[REDACTED]');
    if (secret?.trim()) text = text.replaceAll(secret.trim(), '[REDACTED]');
  }
  return text;
}

async function loadLocalEnv() {
  const values = {};
  for (const name of ['.env.local', '.env']) {
    let raw;
    try {
      raw = await readFile(new URL(`../${name}`, import.meta.url), 'utf8');
    } catch (error) {
      if (error?.code === 'ENOENT') continue;
      throw error;
    }
    for (const line of raw.replace(/^\uFEFF/, '').split(/\r?\n/)) {
      const trimmed = line.trim();
      if (!trimmed || trimmed.startsWith('#')) continue;
      const match = trimmed.match(/^(?:export\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.*)$/);
      if (!match || !ENV_KEYS.has(match[1]) || match[1] in values) continue;
      let val = match[2].trim();
      if (val.length >= 2 && ((val.startsWith('"') && val.endsWith('"')) || (val.startsWith("'") && val.endsWith("'")))) {
        val = val.slice(1, -1);
      }
      val = val.trim();
      if (val) {
        values[match[1]] = val;
        if (match[1].endsWith('_TOKEN')) loadedSecrets.add(val);
      }
    }
  }
  return values;
}

const notice = (message) => process.stderr.write(`${redact(message)}\n`);
const output = (message) => process.stdout.write(`${redact(message)}\n`);

function joinLines(lines) {
  return lines.map((line) => line.trim()).filter(Boolean).reduce((text, line) => {
    const cjk = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\u3000-\u303f\uff00-\uffef]/u;
    const separator = cjk.test(text.slice(-1)) || cjk.test(line[0]) ? '' : ' ';
    return text ? text + separator + line : line;
  }, '');
}

function plain(text) {
  return text.replace(/\*\*/g, '').trim();
}

function extractSection(notes, version) {
  const lines = notes.replace(/^\uFEFF/, '').split(/\r?\n/);
  const escaped = version.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const heading = new RegExp(`^##\\s+v?${escaped}(?=\\s|$)`);
  const start = lines.findIndex((line) => heading.test(line));
  if (start < 0) throw new Error('Requested version section was not found in release notes.');
  const next = lines.findIndex((line, index) => index > start && /^##\s+/.test(line));
  return lines.slice(start + 1, next < 0 ? undefined : next);
}

function extractHighlights(lines) {
  const highlights = [];
  let current = [];
  const flush = () => {
    if (current.length) highlights.push(plain(joinLines(current)));
    current = [];
  };
  for (const line of lines) {
    if (/^-\s+/.test(line)) {
      flush();
      current.push(line.replace(/^-\s+/, ''));
    } else if (/^\s+\S/.test(line) && current.length) {
      current.push(line);
    } else if (line.trim()) {
      flush();
    }
  }
  flush();
  return highlights.filter(Boolean);
}

function summarize(lines, highlights) {
  const firstBullet = lines.findIndex((line) => /^-\s+/.test(line));
  const intro = lines.slice(0, firstBullet < 0 ? lines.length : firstBullet).join('\n');
  const internal = /\b(?:QA|tests?|SHA-?256|Clippy|WSL|dist-release|pnpm|cargo|unittest|UTF-8|Vite|NSIS|mock)\b|测试|验收|回归|自动检查|严格检查|生产构建|发布预检|数据库迁移|未修改 Rust|交付版本统一|标准包包含|安装包|解包|哈希|夹具|校验和|远端发布状态/i;
  const sentences = intro.split(/\n\s*\n/).flatMap((paragraph) =>
    plain(joinLines(paragraph.split('\n'))).split(/(?<=[。！？])|(?<=[.!?])\s+/u),
  ).map((sentence) => sentence.trim()).filter((sentence) =>
    sentence && !/^#|^---$/.test(sentence) && !internal.test(sentence),
  );
  if (sentences.length) return joinLines(sentences);
  notice('Notice: no user-facing intro remains; summary generated from highlight headings.');
  const headings = highlights.slice(0, 2).map((text) => text.split(/[：:]/, 1)[0])
    .filter((heading) => !internal.test(heading));
  if (!headings.length) return '本次更新改善了 Scene Vault 的使用体验。';
  return `本次更新包含：${headings.join('、')}。`;
}

const BUILDING_NOTE = '（若下载链接暂时 404，说明安装包正在云端编译，稍等片刻刷新即可）';

function capSummary(text, maxChars = 300) {
  const chars = Array.from(text.trim());
  if (chars.length <= maxChars) return chars.join('');
  const prefix = chars.slice(0, maxChars - 1).join('');
  const sentenceEnd = Math.max(prefix.lastIndexOf('。'), prefix.lastIndexOf('！'), prefix.lastIndexOf('？'), prefix.lastIndexOf('. '));
  if (sentenceEnd >= Math.floor(maxChars / 2)) return prefix.slice(0, sentenceEnd + 1);
  return `${prefix.replace(/[\s,，、;；:：]+$/u, '')}…`;
}

function httpUrl(value, label) {
  let url;
  try { url = new URL(value); } catch { throw new Error(`${label} must be an absolute HTTP(S) URL.`); }
  if (!['http:', 'https:'].includes(url.protocol) || url.username || url.password) {
    throw new Error(`${label} must be an HTTP(S) URL without embedded credentials.`);
  }
  if (value.includes('?') || value.includes('#')) {
    throw new Error(`${label} must not contain a query or fragment.`);
  }
  return url;
}

function isPrivateLanIpv4(hostname, rawUrl) {
  const match = hostname.match(/^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/);
  if (!match) return false;
  const octets = match.slice(1).map((part) => Number(part));
  if (octets.some((n, i) => String(n) !== match[i + 1] || n < 0 || n > 255)) return false;
  const isRfc1918 = octets[0] === 10
    || (octets[0] === 172 && octets[1] >= 16 && octets[1] <= 31)
    || (octets[0] === 192 && octets[1] === 168);
  if (!isRfc1918) return false;
  const escaped = hostname.replaceAll('.', '\\.');
  return new RegExp(`^http://${escaped}(?::\\d+)?(?:/|$)`, 'i').test(rawUrl);
}

function validatePublishUrl(value, allowInsecureHttp = false) {
  const parsed = httpUrl(value, 'Publish base URL');
  const loopback = ['localhost', '127.0.0.1', '[::1]'].includes(parsed.hostname)
    && /^http:\/\/(?:localhost|127\.0\.0\.1|\[::1\])(?::\d+)?(?:\/|$)/i.test(value);
  const privateLan = isPrivateLanIpv4(parsed.hostname, value);
  if (parsed.protocol !== 'https:' && !loopback && !privateLan && !allowInsecureHttp) {
    throw new Error('Publish API URL requires HTTPS except for HTTP on loopback, private LAN IPv4, or with --allow-insecure-http.');
  }
  const hostname = parsed.hostname.replace(/\.+$/, '');
  if (hostname === 'github.com' || hostname.endsWith('.github.com')) {
    throw new Error('Publish API URL must not point to GitHub; use PUBLIC_WEB_URL or --release-url for the public release link.');
  }
}

function defaultReleaseUrl(version) {
  const queries = [
    ['remote', 'get-url', 'github'],
    ['remote', 'get-url', '--all', 'origin'],
    ['remote', 'get-url', '--push', '--all', 'origin'],
    ['remote', '-v'],
  ];
  for (const args of queries) {
    let lines;
    try {
      lines = execFileSync('git', args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim().split(/\r?\n/);
    } catch { continue; }
    for (const line of lines) {
      const remote = args[1] === '-v' ? line.split(/\s+/)[1] : line.trim();
      const match = remote?.match(/^(?:https:\/\/github\.com\/|ssh:\/\/git@github\.com\/|git@github\.com:)([\w.-]+)\/([\w.-]+?)\/?$/i);
      if (!match) continue;
      const repo = match[2].replace(/\.git$/, '');
      if (!repo || /^\.{1,2}$/.test(repo) || /^\.{1,2}$/.test(match[1])) continue;
      return `https://github.com/${match[1]}/${repo}/releases/tag/${version}`;
    }
  }
  throw new Error('No supported GitHub remote found; supply --release-url.');
}

function defaultPublishedAt(version) {
  const ref = `refs/tags/${version}`;
  const options = { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] };
  try {
    execFileSync('git', ['rev-parse', '--verify', '--quiet', ref], options);
    const raw = execFileSync('git', ['log', '-1', '--format=%cI', ref], options).trim();
    return new Date(raw).toISOString();
  } catch {
    return undefined;
  }
}

function responseField(value) {
  if (!['string', 'number', 'boolean'].includes(typeof value)) return '';
  return Array.from(redact(value).replace(/[\p{Cc}\p{Cf}]/gu, '').trim()).slice(0, 64).join('');
}

async function checkRelease(url) {
  // No publish credentials are included in either request.
  const signal = AbortSignal.timeout(15_000);
  let response = await fetch(url, { method: 'HEAD', signal });
  if (response.status === 405) {
    await response.body?.cancel();
    response = await fetch(url, { method: 'GET', signal });
  }
  await response.body?.cancel();
  if (!response.ok) throw new Error(`Release link check failed (HTTP ${response.status}).`);
}

async function main() {
  const { values } = parseArgs({ options: {
    version: { type: 'string' },
    'dry-run': { type: 'boolean' },
    notes: { type: 'string', default: 'docs/RELEASE_NOTES.md' },
    'release-url': { type: 'string' },
    title: { type: 'string' },
    summary: { type: 'string' },
    'max-highlights': { type: 'string', default: '8' },
    'published-at': { type: 'string' },
    'check-release': { type: 'boolean' },
    'no-building-note': { type: 'boolean' },
    'allow-insecure-http': { type: 'boolean' },
    silent: { type: 'boolean' },
    help: { type: 'boolean', short: 'h' },
  } });
  if (values.help) {
    output(`Usage: node scripts/announce-release.mjs --version vX.Y.Z [options]
  --dry-run                 Print JSON without credentials or network requests
  --notes <path>            Release notes (default: docs/RELEASE_NOTES.md)
  --release-url <url>       Public release URL (overrides PUBLIC_WEB_URL and GitHub remote)
  --title <text>            Announcement title
  --summary <text>          User-facing summary (up to 300 characters)
  --max-highlights <N>      Positive highlight limit (default: 8)
  --published-at <iso>      ISO 8601 timestamp (default: git tag time if present, else omitted)
  --check-release           Verify public release URL returns HTTP 2xx before sending
  --no-building-note        Omit the default "404 means CI is still building" note
  --allow-insecure-http     Allow plain HTTP publish URLs on custom non-HTTPS hosts
  --silent                  Suppress default role mention (sends mentionRole: null)
  --help, -h                Show help
Environment: DISCORD_PUBLISH_URL or RELEASE_PUBLISH_URL;
             DISCORD_PUBLISH_TOKEN or RELEASE_PUBLISH_TOKEN.
Optional: PUBLIC_WEB_URL (public repository base or current release URL).
Requires Node.js 18.3+. Run after pushing the release tag.`);
    return;
  }
  const [nodeMajor, nodeMinor] = process.versions.node.split('.').map(Number);
  if (nodeMajor < 18 || (nodeMajor === 18 && nodeMinor < 3)) {
    throw new Error('Node.js 18.3+ is required.');
  }
  const plainVersion = (values.version ?? '').replace(/^v/, '');
  const numeric = '(?:0|[1-9]\\d*)';
  const prerelease = '(?:0|[1-9]\\d*|\\d*[A-Za-z-][0-9A-Za-z-]*)';
  const semver = new RegExp(`^${numeric}\\.${numeric}\\.${numeric}(?:-${prerelease}(?:\\.${prerelease})*)?(?:\\+[0-9A-Za-z-]+(?:\\.[0-9A-Za-z-]+)*)?$`);
  if (!semver.test(plainVersion)) throw new Error('--version must be a valid version such as v1.2.3 or 1.2.3.');
  const version = `v${plainVersion}`;
  const limit = Number(values['max-highlights']);
  if (!/^[1-9]\d*$/.test(values['max-highlights']) || !Number.isSafeInteger(limit)) {
    throw new Error('--max-highlights must be a positive integer.');
  }
  const publishedAt = values['published-at'] ?? defaultPublishedAt(version);
  if (values['published-at'] !== undefined) {
    if (!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$/.test(publishedAt) || !Number.isFinite(Date.parse(publishedAt))) {
      throw new Error('--published-at must be an ISO 8601 timestamp with a timezone.');
    }
    // Date.parse normalizes impossible calendar dates such as February 30.
    const calendarDate = publishedAt.slice(0, 10);
    if (new Date(`${calendarDate}T00:00:00Z`).toISOString().slice(0, 10) !== calendarDate) {
      throw new Error('--published-at must contain a valid calendar date.');
    }
  }
  const section = extractSection(await readFile(values.notes, 'utf8'), plainVersion);
  const highlights = extractHighlights(section);
  if (!highlights.length) throw new Error('Release notes must contain at least one top-level highlight bullet.');
  const rawSummary = (values.summary ?? summarize(section, highlights)).trim();
  const appendNote = !values['no-building-note'] && !rawSummary.includes('404');
  const noteLength = appendNote ? Array.from(BUILDING_NOTE).length : 0;
  const baseSummary = capSummary(rawSummary, 300 - noteLength);
  const summary = baseSummary ? (appendNote ? `${baseSummary}${BUILDING_NOTE}` : baseSummary) : '';
  const title = (values.title ?? `Scene Vault ${version} 发布`).trim();
  if (!summary || !title) throw new Error('Title and summary must not be empty.');
  if (highlights.length > limit) notice(`Notice: highlights truncated from ${highlights.length} to ${limit}.`);
  const localEnv = await loadLocalEnv();
  const publicWebUrl = process.env.PUBLIC_WEB_URL?.trim() || localEnv.PUBLIC_WEB_URL;
  let releaseUrl = values['release-url'];
  if (releaseUrl === undefined && publicWebUrl) {
    httpUrl(publicWebUrl, 'PUBLIC_WEB_URL');
    const cleanBase = publicWebUrl.replace(/\/+$/, '');
    const releasePath = `/releases/tag/${version}`;
    releaseUrl = cleanBase.endsWith(releasePath) ? cleanBase : `${cleanBase}${releasePath}`;
  }
  releaseUrl ??= defaultReleaseUrl(version);
  httpUrl(releaseUrl, '--release-url');
  const payload = {
    idempotencyKey: `release:scene-vault:${version}`,
    destinationKey: 'product_updates',
    project: 'scene-vault',
    version,
    title,
    summary,
    highlights: highlights.slice(0, limit),
    releaseUrl,
    ...(publishedAt !== undefined ? { publishedAt } : {}),
    ...(values.silent ? { mentionRole: null } : {}),
  };
  const readEnv = (key) => process.env[key]?.trim() || localEnv[key] || '';
  const base = readEnv('DISCORD_PUBLISH_URL') || readEnv('RELEASE_PUBLISH_URL');
  const baseUrl = base.replace(/\/+$/, '');
  if (base) validatePublishUrl(baseUrl, Boolean(values['allow-insecure-http']));
  if (values['dry-run']) {
    output(JSON.stringify(payload, null, 2));
    return;
  }
  const token = readEnv('DISCORD_PUBLISH_TOKEN') || readEnv('RELEASE_PUBLISH_TOKEN');
  if (!baseUrl || !token) throw new Error('Publish URL and token are required (set env vars or repo-root .env.local / .env).');
  if (values['check-release']) await checkRelease(releaseUrl);
  const response = await fetch(`${baseUrl}/api/publish/releases`, {
    method: 'POST',
    headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json', Accept: 'application/json' },
    redirect: 'error',
    signal: AbortSignal.timeout(15_000),
    body: JSON.stringify(payload),
  });
  // Read only allowlisted scalar fields; never echo the raw response body.
  const result = await response.json().catch(() => null);
  const status = responseField(result?.status);
  const code = responseField(result?.code);
  const details = `HTTP ${response.status}${status ? `; status: ${status}` : ''}${code ? `; code: ${code}` : ''}`;
  if (!response.ok) throw new Error(`Publish request failed (${details}).`);
  if (status === 'idempotent') {
    output(`Idempotent hit: Scene Vault ${version} was already published (${details}).`);
  } else {
    output(`Published Scene Vault ${version} (${details}).`);
  }
}

main().catch((error) => {
  notice(`Error: ${error.message}`);
  process.exitCode = 1;
});
