// Verifies host lightbox URL whitelist (docs/06 V2-02 DoD):
// allows current book /raw/ protocol assets and safe bitmap data URLs; rejects everything else.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { JSDOM, VirtualConsole } from 'jsdom';

// Extract the pure validator from Reader.tsx and run it in isolation so the test stays fast
// and tests the exact production implementation.
const readerSource = readFileSync(new URL('../src/components/Reader.tsx', import.meta.url), 'utf8');
const match = readerSource.match(
  /const SAFE_BITMAP_DATA_RE =[\s\S]*?export function isAllowedLightboxSrc\([\s\S]*?\n\}/,
);
assert.ok(match, 'isAllowedLightboxSrc not found in Reader.tsx');
const jsBody = match[0].replace(/:\s*string/g, '').replace(/:\s*boolean/g, '').replace('export function', 'function');

const dom = new JSDOM('<!doctype html><html><body></body></html>', {
  url: 'http://tauri.localhost/',
  virtualConsole: new VirtualConsole(),
});
const { isAllowedLightboxSrc } = new dom.window.Function(`${jsBody}\nreturn { isAllowedLightboxSrc };`)();

const ORIGIN = 'http://inkline.localhost';
const UNIX_ORIGIN = 'inkline://localhost';
const BOOK = 'a'.repeat(64);

// Allowed: current book's own /raw/ assets (including percent-encoded `#`).
assert.equal(isAllowedLightboxSrc(`${ORIGIN}/book/${BOOK}/raw/OEBPS/Images/fig.png`, ORIGIN, BOOK), true);
assert.equal(isAllowedLightboxSrc(`${ORIGIN}/book/${BOOK}/raw/OEBPS/Images/fig%231.png`, ORIGIN, BOOK), true);
assert.equal(isAllowedLightboxSrc(`${UNIX_ORIGIN}/book/${BOOK}/raw/OEBPS/Images/fig.png`, UNIX_ORIGIN, BOOK), true);
// Allowed: safe raster bitmap data URLs.
for (const mime of ['png', 'jpeg', 'jpg', 'gif', 'webp', 'avif']) {
  assert.equal(isAllowedLightboxSrc(`data:image/${mime};base64,AAAA`, ORIGIN, BOOK), true, mime);
}

// Rejected: foreign origins, file/javascript, data:image/svg+xml, other books, path traversal, control chars.
for (const bad of [
  'http://evil.example/a.png',
  'https://example.com/a.png',
  'file:///C:/secret.png',
  'javascript:alert(1)',
  'data:image/svg+xml;base64,PHN2Zz4=',
  `${ORIGIN}/book/${'b'.repeat(64)}/raw/OEBPS/Images/fig.png`,
  `${ORIGIN}/book/${BOOK}/raw/../../other/raw/x.png`,
  `${ORIGIN}/book/${BOOK}/raw/%2e%2e/%2e%2e/secret`,
  `${ORIGIN}/book/${BOOK}/raw/OEBPS/Images/fig.png\n`,
  `http://user@inkline.localhost/book/${BOOK}/raw/OEBPS/Images/fig.png`,
  `${ORIGIN}/book/${BOOK}/raw/OEBPS/Images/fig.png?x=1`,
]) {
  assert.equal(isAllowedLightboxSrc(bad, ORIGIN, BOOK), false, `must reject ${bad}`);
}

dom.window.close();
console.log('lightbox whitelist check passed');
