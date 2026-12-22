// Checks the design the app ships: only what was approved, readable in both
// modes, and safe against old or broken saved choices.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { resolve, validate } from '../chroma/chroma.mjs';
import project from '../chroma/project.mjs';

const read = (name) => readFileSync(new URL(`../${name}`, import.meta.url), 'utf8');
const light = (hex) => {
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255).map((v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
const contrast = (a, b) => {
  const [hi, lo] = [light(a), light(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
};

test('only Monochrome is approved, and it starts dark', () => {
  assert.doesNotThrow(() => validate(project));
  assert.deepEqual(Object.keys(project.themeTokens), ['monochrome']);
  assert.equal(project.showThemePicker, false);
  assert.equal(resolve(project, {}, { dark: false }).scheme, 'dark');
});

test('the mode follows the choice, and the system only when asked to', () => {
  for (const dark of [true, false]) {
    assert.equal(resolve(project, { mode: 'light' }, { dark }).scheme, 'light');
    assert.equal(resolve(project, { mode: 'dark' }, { dark }).scheme, 'dark');
    assert.equal(resolve(project, { mode: 'system' }, { dark }).scheme, dark ? 'dark' : 'light');
  }
});

test('an outdated saved choice falls back to the start values', () => {
  const state = resolve(project, { theme: 'jade', mode: 'sepia' });
  assert.deepEqual([state.theme, state.mode], ['monochrome', 'dark']);
  assert.equal(resolve(project, { theme: 'jade', mode: 'light' }).mode, 'light');
});

test('text is readable on the surfaces it stands on', () => {
  for (const mode of ['light', 'dark']) {
    const { vars, appColors } = resolve(project, { mode });
    const pairs = {
      'text on canvas': [vars.text, vars.canvas],
      'text on panel': [vars.text, vars.panel],
      'muted on canvas': [vars.muted, vars.canvas],
      'muted on panel': [vars.muted, vars.panel],
      'muted on selection': [vars.muted, vars.selection],
      'text on selection': [vars.onSelection, vars.selection],
      'main action': [vars.onPrimary, vars.primary],
      'changed text on panel': [appColors.changedText.normal, vars.panel],
      'changed text on selection': [appColors.changedText.selected, vars.selection],
    };
    for (const [name, [text, surface]] of Object.entries(pairs)) {
      const ratio = contrast(text, surface);
      assert.ok(ratio >= 4.5, `${mode}, ${name}: ${ratio.toFixed(2)}`);
    }
  }
});

test('every variable and file the style sheet asks for exists', () => {
  const css = read('style.css');
  const names = Object.keys(resolve(project).vars).map((key) => `--ch-${key.replace(/[A-Z]/g, (l) => `-${l.toLowerCase()}`)}`);
  const used = [...new Set([...css.matchAll(/var\((--ch-[\w-]+)/g)].map((m) => m[1]))];
  assert.deepEqual(used.filter((name) => !names.includes(name)), []);
  const files = [...css.matchAll(/url\("(?!data:)([^"]+)"\)/g)].map((m) => m[1]);
  assert.deepEqual(files.filter((file) => !existsSync(new URL(`../${file}`, import.meta.url))), []);
});

test('changed words take the selection value wherever the list has that surface', () => {
  const css = read('style.css');
  const rule = css.match(/([^{}]+)\{ color: var\(--ch-app-changed-text-selected\); \}/)[1];
  for (const surface of ['.table-wrap.over', 'tr:hover', '.row-unsure']) assert.ok(rule.includes(`${surface} .name mark`), surface);
});
