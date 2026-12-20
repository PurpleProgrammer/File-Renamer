// Checks the interface texts without starting the app: both languages have
// the same keys and the same {placeholders}, and every key the page and the
// script ask for by name exists. Run with `node --test ui/tests`.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';

const read = (name) => readFileSync(new URL(`../${name}`, import.meta.url), 'utf8');
const sandbox = {};
vm.runInNewContext(`${read('i18n.js')}\nthis.TEXTS = TEXTS;`, sandbox);
const { de, en } = sandbox.TEXTS;
const placeholders = (text) => [...String(text).matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();

test('German and English have the same keys', () => {
  const onlyDe = Object.keys(de).filter((k) => !(k in en));
  const onlyEn = Object.keys(en).filter((k) => !(k in de));
  assert.deepEqual({ onlyDe, onlyEn }, { onlyDe: [], onlyEn: [] });
});

test('German and English use the same placeholders', () => {
  const differ = Object.keys(de).filter((k) => k in en && placeholders(de[k]).join() !== placeholders(en[k]).join());
  assert.deepEqual(differ, []);
});

test('no text is empty and German uses ss, not ß', () => {
  const empty = Object.keys(de).filter((k) => !String(de[k]).trim() || !String(en[k] ?? 'x').trim());
  assert.deepEqual(empty, []);
  const sharpS = Object.keys(de).filter((k) => String(de[k]).includes('ß'));
  assert.deepEqual(sharpS, []);
});

test('every key the page names exists', () => {
  const html = read('index.html');
  const keys = [...html.matchAll(/data-i18n(?:-[a-z]+)?="([^"]+)"/g)].map((m) => m[1]);
  assert.ok(keys.length > 50);
  assert.deepEqual(keys.filter((k) => !(k in de)), []);
});

test('every key the script names in full exists', () => {
  const js = read('app.js');
  // Only literal keys: t('a.b') and hasText('a.b'); built keys are checked in use.
  const keys = [...js.matchAll(/\b(?:t|hasText)\('([a-z_]+\.[a-z0-9_.]+)'/g)].map((m) => m[1]);
  assert.ok(keys.length > 100);
  assert.deepEqual([...new Set(keys.filter((k) => !(k in de)))], []);
});
