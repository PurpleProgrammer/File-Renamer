// Renovo interface. Talks to the Rust core through Tauri commands.
'use strict';

const MODES = ['movie', 'series', 'music', 'photo', 'general'];
const DEFAULT_TEMPLATE = {
  movie: '{n}[ ({y})]',
  series: '{n} - {S00E00}[ - {t}]',
  music: '[{track:02} ]{artist} - {title}',
  photo: '{date:%Y-%m-%d %H.%M.%S}',
  general: '{fn}',
};
const PLACEHOLDERS = {
  movie: ['{n}', '{y}', '{original}', '{fn}', '[ ({y})]', '{n|dots}', '{n|replace(:,)}', '[ {vf}]', '[ {vc}]', '[ {ac}]', '[ {lang|upper}]'],
  series: ['{n}', '{S00E00}', '{s00e00}', '{sxe}', '{t}', '{s:02}', '{e:02}', '{y}', '{airdate}', '[ {vf}]', '[ {vc}]', '/'],
  music: ['{artist}', '{albumartist}', '{album}', '{title}', '{track:02}', '{disc}', '{year}', '{genre}', '/'],
  photo: ['{date:%Y-%m-%d %H.%M.%S}', '{date:%Y}', '{date:%m}', '{camera}', '{make}', '{fn}', '{i:03}', '/'],
  general: ['{fn}', '{i:03}', '{folder}', '{modified:%Y-%m-%d}', '{fn|lower}', '{fn|ascii}', '/'],
};
const RULE_DEFAULTS = {
  replace: { type: 'replace', find: '', with: '', regex: false, case_sensitive: false },
  case: { type: 'case', mode: 'title' },
  insert: { type: 'insert', text: '', position: 'end' },
  remove: { type: 'remove', from: 0, count: 1 },
  trim: { type: 'trim' },
  number: { type: 'number', start: 1, step: 1, pad: 2, position: 'end', separator: ' ' },
};

const state = {
  view: 'movie',
  files: { movie: [], series: [], music: [], photo: [], general: [] },
  items: [],
  // Films or series the files were matched to, and what the user chose instead.
  groups: [],
  picks: { movie: {}, series: {} },
  // The row whose list of matches is open: { key, source, focus }.
  chooser: null,
  // Episodes assigned by hand, by file: { season, number }.
  episodePicks: {},
  // The row whose list of episodes is open: { source, id, season }.
  episodePicker: null,
  // Episode lists that were loaded, by source, language and series: an array, or a string when loading failed.
  episodeLists: {},
  // Videos that want subtitles: rows of { path, state, offers, pick, saved, error }; state is searching, found, none, saving, done or failed.
  subtitles: { rows: [], busy: false, remaining: null },
  // Archives to unpack: rows of { path, state, outcome, removed, error }; state is waiting, working, done or failed.
  archives: { rows: [], output: null, busy: false },
  // MKV files whose tracks are rearranged: rows of { path, state, tracks, outcome, percent, error };
  // state is reading, ready, different, failed, working or done. The model is the file the
  // layout is arranged on; the layout lists its tracks in their new order. Tools: undefined
  // until asked, then null or [folder, version]. Mode is hand (arranged on the model) or
  // preset (each file arranged on its own by the rules of the preset at index `preset` among
  // the saved ones); a row then carries the preset's plan for it, or planError.
  tracks: { rows: [], model: null, layout: [], output: null, lastOutput: null, busy: false, tools: undefined, mode: 'hand', preset: 0 },
  // The search for a newer version: what is running, what was found.
  update: { busy: null, found: null, error: null, checked: false },
  // Groups whose list of missing episodes is unfolded.
  missingOpen: new Set(),
  rules: [],
  output: null,
  query: { movie: '', series: '' },
  settings: null,
  busy: false,
  previewRun: 0,
  sums: { files: [], rows: [], verify: null },
  // What the last look at each watched folder did.
  watched: [],
};

const $ = (id) => document.getElementById(id);
const el = (tag, cls, text) => {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  if (text !== undefined) node.textContent = text;
  return node;
};
const baseName = (p) => String(p).split(/[\\/]/).pop();
const dirName = (p) => String(p).replace(/[\\/][^\\/]*$/, '');
const isRename = () => MODES.includes(state.view);

let invoke;
let dialog;

// ---------- Start ----------

async function start() {
  catchUiErrors();
  const tauri = window.__TAURI__;
  if (tauri) {
    invoke = tauri.core.invoke;
    dialog = tauri.dialog;
    const { listen } = tauri.event;
    listen('tauri://drag-enter', () => dropZone()?.classList.add('over'));
    listen('tauri://drag-leave', () => dropZone()?.classList.remove('over'));
    listen('tauri://drag-drop', (event) => {
      dropZone()?.classList.remove('over');
      addPaths(event.payload.paths || []);
    });
    listen('watch', (event) => watched(event.payload || []));
    listen('update-progress', (event) => updateProgress(event.payload));
    listen('tracks-progress', (event) => trackProgress(event.payload));
    // The app was started again while it was running, perhaps with a folder.
    listen('open-paths', (event) => {
      if (!isRename()) show(MODES.includes(state.settings.last_view) ? state.settings.last_view : 'movie');
      addPaths(event.payload || []);
    });
  } else {
    // Opened in a browser: use sample data so the interface can be tried without the app.
    await new Promise((resolve, reject) => {
      const script = document.createElement('script');
      script.src = 'mock.js';
      script.onload = resolve;
      script.onerror = reject;
      document.head.append(script);
    });
    invoke = window.MOCK.invoke;
    dialog = window.MOCK.dialog;
  }

  state.settings = await invoke('settings_get');
  setLanguage(state.settings.ui_language);
  const info = await invoke('app_info');
  $('version').textContent = `Version ${info.version}`;
  $('settings-home').textContent = t('settings.home', { path: info.home });
  $('action').value = state.settings.action || 'move';
  $('conflict').value = state.settings.on_conflict || 'skip';

  bind();
  buildRuleMenu();
  show(MODES.includes(state.settings.last_view) ? state.settings.last_view : 'movie');
  if (window.MOCK?.autoload) addPaths(window.MOCK.autoload);
  // Started from the Explorer menu: the folder is opened in the view used last.
  nameTray();
  const given = await invoke('startup_paths');
  if (given.length) addPaths(given);
  if (state.settings.check_updates) checkUpdate(true);
  if (!state.settings.welcomed) openWelcome();
  else offerCrashReport();
}

function dropZone() {
  if (isRename()) return $('drop-rename');
  if (state.view === 'checksums') return $('drop-sums');
  if (state.view === 'archives') return $('drop-archives');
  if (state.view === 'tracks') return $('drop-tracks');
  if (state.view === 'subtitles') return $('drop-subtitles');
  return null;
}

function bind() {
  bindReport();
  bindWelcome();
  document.querySelectorAll('.rail-item').forEach((b) => b.addEventListener('click', () => show(b.dataset.view)));
  document.querySelectorAll('[data-pick]').forEach((b) => b.addEventListener('click', () => pick(b.dataset.pick)));

  let timer;
  const later = () => {
    clearTimeout(timer);
    timer = setTimeout(refresh, 300);
  };
  $('template').addEventListener('input', () => {
    state.settings.templates[state.view] = $('template').value;
    saveSettings(true);
    later();
  });
  $('query').addEventListener('input', () => {
    state.query[state.view] = $('query').value;
    later();
  });
  $('source').addEventListener('change', () => {
    if (state.view === 'series') {
      state.settings.series_source = $('source').value;
      saveSettings(true);
    }
    // Ids belong to one source.
    if (state.picks[state.view]) state.picks[state.view] = {};
    state.chooser = null;
    state.episodePicker = null;
    refresh();
  });
  $('clear').addEventListener('click', () => {
    state.files[state.view] = [];
    if (state.view === 'series') state.episodePicks = {};
    state.episodePicker = null;
    refresh();
  });
  $('output').addEventListener('click', chooseOutput);
  $('action').addEventListener('change', () => {
    state.settings.action = $('action').value;
    saveSettings(true);
    renderSummary();
  });
  $('conflict').addEventListener('change', () => {
    state.settings.on_conflict = $('conflict').value;
    saveSettings(true);
    renderSummary();
  });
  $('go').addEventListener('click', go);
  $('rule-add').addEventListener('change', () => {
    const type = $('rule-add').value;
    if (type) state.rules.push({ ...RULE_DEFAULTS[type] });
    $('rule-add').value = '';
    renderRules();
    refresh();
  });

  $('subs-files').addEventListener('click', () => pick('files'));
  $('subs-folder').addEventListener('click', () => pick('folder'));
  $('subs-clear').addEventListener('click', () => {
    if (state.subtitles.busy) return;
    state.subtitles.rows = [];
    renderSubtitles();
  });
  $('subs-go').addEventListener('click', downloadSubtitles);
  $('arc-files').addEventListener('click', () => pick('files'));
  $('arc-folder').addEventListener('click', () => pick('folder'));
  $('arc-output').addEventListener('click', async (event) => {
    state.archives.output = event.shiftKey ? null : (await dialog.open({ directory: true })) || null;
    renderArchives();
  });
  $('arc-clear').addEventListener('click', () => {
    if (state.archives.busy) return;
    state.archives.rows = [];
    renderArchives();
  });
  $('arc-go').addEventListener('click', unpackArchives);
  $('arc-rename').addEventListener('click', () => {
    const files = state.archives.rows.flatMap((row) => row.outcome?.files || []);
    show(MODES.includes(state.settings.last_view) ? state.settings.last_view : 'movie');
    addPaths(files);
  });
  $('trk-files').addEventListener('click', () => pick('files'));
  $('trk-folder').addEventListener('click', () => pick('folder'));
  $('trk-replace').addEventListener('click', () => {
    if (state.tracks.busy) return;
    state.tracks.output = null;
    renderTracks();
  });
  // The folder chosen before is taken again; the button beside it chooses another.
  $('trk-elsewhere').addEventListener('click', () => {
    const box = state.tracks;
    if (box.busy || box.output) return;
    if (!box.lastOutput) return pickTrackOutput();
    box.output = box.lastOutput;
    renderTracks();
  });
  $('trk-output').addEventListener('click', pickTrackOutput);
  $('trk-clear').addEventListener('click', () => {
    const box = state.tracks;
    if (box.busy) return;
    Object.assign(box, { rows: [], model: null, layout: [] });
    renderTrackLanguages();
    renderTracks();
  });
  $('trk-reset').addEventListener('click', () => {
    if (state.tracks.busy || !state.tracks.model) return;
    state.tracks.layout = state.tracks.model.tracks.map(wantedFrom);
    renderTracks();
  });
  $('trk-all').addEventListener('change', () => {
    if (state.tracks.busy) return;
    for (const wanted of state.tracks.layout) wanted.keep = $('trk-all').checked;
    renderTracks();
  });
  $('trk-go').addEventListener('click', applyTracks);
  document.querySelectorAll('#trk-modes .trk-mode').forEach((button) =>
    button.addEventListener('click', () => {
      if (state.tracks.busy) return;
      state.tracks.mode = button.dataset.mode;
      if (state.tracks.mode === 'preset') replan();
      renderTracks();
    }),
  );
  $('trk-preset').addEventListener('change', () => {
    state.tracks.preset = Number($('trk-preset').value);
    replan();
    renderTracks();
  });
  $('trk-preset-new').addEventListener('click', () => addPreset({ name: t('trk.preset_untitled'), audio: [], subtitles: [], other_audio: 'keep', other_subtitles: 'keep' }));
  $('trk-save-preset').addEventListener('click', () => $('trk-preset-from').click());
  $('trk-preset-from').addEventListener('click', async () => {
    const { model, layout } = state.tracks;
    if (!model) return;
    const preset = await invoke('tracks_preset_from', { name: t('trk.preset_untitled'), model: model.tracks, layout });
    addPreset(preset);
  });
  $('trk-preset-delete').addEventListener('click', () => {
    const list = presets();
    const gone = list[state.tracks.preset];
    if (!gone || state.tracks.busy) return;
    list.splice(state.tracks.preset, 1);
    state.tracks.preset = Math.max(0, state.tracks.preset - 1);
    presetsChanged(true);
    toast(t('trk.preset_deleted', { name: gone.name }));
  });
  $('trk-preset-name').addEventListener('input', () => {
    const preset = currentPreset();
    if (!preset) return;
    preset.name = $('trk-preset-name').value;
    $('trk-preset').options[$('trk-preset').selectedIndex].textContent = preset.name.trim() || t('trk.preset_untitled');
    presetsChanged(false);
  });
  $('trk-rename').addEventListener('click', () => {
    const files = state.tracks.rows.filter((row) => row.state === 'done').map((row) => row.target);
    show(MODES.includes(state.settings.last_view) ? state.settings.last_view : 'movie');
    addPaths(files);
  });
  $('sum-files').addEventListener('click', () => pick('files'));
  $('sum-folder').addEventListener('click', () => pick('folder'));
  $('sum-algo').addEventListener('change', computeSums);
  $('sum-save').addEventListener('click', saveSums);
  $('sum-verify').addEventListener('click', verifySums);

  $('set-menu').addEventListener('change', async () => {
    const box = $('set-menu');
    try {
      await invoke('context_menu_set', { enabled: box.checked, label: t('menu.label') });
      toast(t(box.checked ? 'toast.menu_on' : 'toast.menu_off'));
    } catch (error) {
      box.checked = !box.checked;
      fail(error);
    }
  });

  $('update-check').addEventListener('click', () => checkUpdate(false));
  $('update-install').addEventListener('click', installUpdate);
  $('update-page').addEventListener('click', () => invoke('open_releases').catch(fail));
  $('set-updates').addEventListener('change', () => {
    state.settings.check_updates = $('set-updates').checked;
    saveSettings(false);
  });
  $('set-beta').addEventListener('change', async () => {
    state.settings.beta_updates = $('set-beta').checked;
    await saveSettings(false);
    // What counts as newer has changed: look again right away.
    state.update = { busy: null, found: null, error: null, checked: false };
    checkUpdate(false);
  });
  $('set-no-trash').addEventListener('change', () => {
    state.settings.replace_without_trash = $('set-no-trash').checked;
    saveSettings(false);
  });
  $('set-background').addEventListener('change', async () => {
    state.settings.background = $('set-background').checked;
    await saveSettings(false);
    // Without the icon beside the clock, a start without window would show nothing.
    if (!state.settings.background && $('set-autostart').checked) {
      await invoke('autostart_set', { enabled: false }).catch(fail);
    }
    renderBackground();
  });
  $('set-autostart').addEventListener('change', async () => {
    const box = $('set-autostart');
    try {
      await invoke('autostart_set', { enabled: box.checked });
    } catch (error) {
      box.checked = !box.checked;
      fail(error);
    }
  });

  $('watch-add').addEventListener('click', async () => {
    const folder = await dialog.open({ directory: true });
    if (!folder) return;
    const watches = state.settings.watches || (state.settings.watches = []);
    if (watches.some((w) => w.folder === folder)) return;
    watches.push({ folder, mode: MODES.includes(state.settings.last_view) && state.settings.last_view !== 'general' ? state.settings.last_view : 'movie', output: null, action: 'move', enabled: true, unpack: false });
    await saveSettings(false);
    renderWatches();
  });

  $('settings-form').addEventListener('submit', async (event) => {
    event.preventDefault();
    Object.assign(state.settings, {
      tmdb_key: $('set-key').value.trim(),
      acoustid_key: $('set-acoustid').value.trim(),
      opensubtitles_key: $('set-os-key').value.trim(),
      opensubtitles_user: $('set-os-user').value.trim(),
      opensubtitles_password: $('set-os-password').value,
      subtitle_languages: $('set-os-langs').value.trim(),
      mkvtoolnix_path: $('set-mkvtoolnix').value.trim(),
      language: $('set-lang').value,
      series_source: $('set-series').value,
      ui_language: $('set-ui').value,
    });
    await saveSettings(false);
    state.tracks.tools = undefined;
    renderToolsHelp();
    setLanguage(state.settings.ui_language);
    nameTray();
    buildRuleMenu();
    toast(t('toast.saved'));
  });
}

async function saveSettings(quiet) {
  try {
    await invoke('settings_set', { settings: state.settings });
  } catch (error) {
    if (!quiet) fail(error);
  }
}

// ---------- Views ----------

function show(view) {
  state.view = view;
  document.querySelectorAll('.rail-item').forEach((b) => {
    if (b.dataset.view === view) b.setAttribute('aria-current', 'page');
    else b.removeAttribute('aria-current');
  });
  $('view-rename').hidden = !isRename();
  for (const page of ['subtitles', 'archives', 'tracks', 'checksums', 'history', 'settings']) $(`view-${page}`).hidden = view !== page;

  if (isRename()) {
    $('rename-title').textContent = t(`nav.${view}`);
    if (state.settings.last_view !== view) {
      state.settings.last_view = view;
      saveSettings(true);
    }
    const online = view === 'movie' || view === 'series';
    document.querySelectorAll('.online-only').forEach((n) => (n.hidden = !online));
    $('template').value = state.settings.templates[view] || DEFAULT_TEMPLATE[view];
    $('template').placeholder = DEFAULT_TEMPLATE[view];
    $('query').value = state.query[view] || '';
    $('query').placeholder = t('rename.query_ph');
    $('source').value = view === 'movie' ? 'tmdb' : state.settings.series_source;
    $('source').disabled = view === 'movie';
    $('rules-panel').hidden = view !== 'general';
    $('empty-hint').textContent = t(`empty.${view}`);
    renderChips();
    renderRules();
    renderOutput();
    refresh();
  } else if (view === 'history') {
    renderHistory();
  } else if (view === 'settings') {
    $('set-key').value = state.settings.tmdb_key || '';
    $('set-acoustid').value = state.settings.acoustid_key || '';
    $('set-os-key').value = state.settings.opensubtitles_key || '';
    $('set-os-user').value = state.settings.opensubtitles_user || '';
    $('set-os-password').value = state.settings.opensubtitles_password || '';
    $('set-os-langs').value = state.settings.subtitle_languages || '';
    $('set-mkvtoolnix').value = state.settings.mkvtoolnix_path || '';
    renderToolsHelp();
    $('set-lang').value = state.settings.language || 'de';
    $('set-series').value = state.settings.series_source || 'tvmaze';
    $('set-ui').value = state.settings.ui_language || '';
    invoke('context_menu_get').then((on) => {
      $('set-menu-field').hidden = on === null;
      $('set-menu').checked = on === true;
    });
    $('set-no-trash').checked = !!state.settings.replace_without_trash;
    $('set-updates').checked = !!state.settings.check_updates;
    $('set-beta').checked = !!state.settings.beta_updates;
    renderUpdate();
    renderBackground();
    renderWatches();
    invoke('watch_status').then((passes) => {
      state.watched = passes || [];
      renderWatches();
    });
  } else if (view === 'archives') {
    renderArchives();
  } else if (view === 'tracks') {
    renderTracks();
    askTools().then(renderTracks);
  } else if (view === 'subtitles') {
    renderSubtitles();
  } else if (view === 'checksums') {
    renderSums();
  }
}

function renderChips() {
  const box = $('chips');
  box.replaceChildren();
  for (const text of PLACEHOLDERS[state.view]) {
    const chip = el('button', 'chip', text);
    chip.type = 'button';
    explainOnHover(chip, describePlaceholder(text, state.view));
    chip.addEventListener('click', () => {
      const input = $('template');
      const [from, to] = [input.selectionStart ?? input.value.length, input.selectionEnd ?? input.value.length];
      input.setRangeText(text, from, to, 'end');
      input.focus();
      input.dispatchEvent(new Event('input'));
    });
    box.append(chip);
  }
}

// What a placeholder chip stands for, one line per part: the value, its format, its filters, the brackets.
function describePlaceholder(text, mode) {
  if (text === '/') return [t('ph.slash')];
  const optional = text.startsWith('[') && text.endsWith(']');
  const field = /\{([^{}]+)\}/.exec(text);
  if (!field) return [];
  const [head, ...filters] = field[1].split('|');
  const colon = head.indexOf(':');
  const key = (colon < 0 ? head : head.slice(0, colon)).trim();
  const spec = colon < 0 ? '' : head.slice(colon + 1).trim();
  const lines = [];
  const meaning = [`ph.${mode}.${key}`, `ph.${key}`].find(hasText);
  if (meaning) lines.push(t(meaning));
  if (/^\d+$/.test(spec)) lines.push(t('ph.width', { n: String(Number(spec)) }));
  else if (spec.includes('%')) lines.push(t('ph.dateformat'));
  for (const filter of filters) {
    const call = /^\s*(\w+)\s*(?:\((.*)\))?\s*$/.exec(filter);
    if (!call || !hasText(`ph.filter.${call[1]}`)) continue;
    const [a = '', b = ''] = (call[2] ?? '').split(',');
    const result = b ? t('ph.filter.replace_with', { b }) : t('ph.filter.replace_none');
    lines.push(t(`ph.filter.${call[1]}`, { a, b: result }));
  }
  if (optional) lines.push(t('ph.optional'));
  return lines;
}

// Shows the lines in a small box under the element while the pointer or the keyboard focus rests on it.
function explainOnHover(target, lines) {
  if (!lines.length) return;
  target.setAttribute('aria-description', lines.join(' '));
  const show = () => {
    const tip = $('tip');
    tip.replaceChildren(...lines.map((line) => el('p', '', line)));
    tip.hidden = false;
    const at = target.getBoundingClientRect();
    const size = tip.getBoundingClientRect();
    const left = Math.max(8, Math.min(at.left, window.innerWidth - size.width - 8));
    const below = at.bottom + 6;
    tip.style.left = `${left}px`;
    tip.style.top = `${below + size.height > window.innerHeight - 8 ? at.top - size.height - 6 : below}px`;
  };
  const hide = () => ($('tip').hidden = true);
  target.addEventListener('mouseenter', show);
  target.addEventListener('focus', show);
  target.addEventListener('mouseleave', hide);
  target.addEventListener('blur', hide);
  target.addEventListener('click', hide);
  target.addEventListener('keydown', (event) => event.key === 'Escape' && hide());
}

// ---------- Files ----------

async function pick(kind) {
  try {
    const picked = kind === 'folder' ? await dialog.open({ directory: true, multiple: true }) : await dialog.open({ multiple: true });
    if (!picked) return;
    addPaths(Array.isArray(picked) ? picked : [picked]);
  } catch (error) {
    fail(error);
  }
}

async function addPaths(paths) {
  if (!paths.length) return;
  try {
    if (state.view === 'checksums') {
      const files = await invoke('expand', { paths, recursive: true, mode: 'general' });
      state.sums.files = unique([...state.sums.files, ...files]);
      state.sums.verify = null;
      computeSums();
      return;
    }
    if (state.view === 'subtitles') {
      const found = await invoke('subtitles_find', { paths });
      const known = new Set(state.subtitles.rows.map((row) => row.path));
      const fresh = found.filter((path) => !known.has(path)).map((path) => ({ path, state: 'searching' }));
      state.subtitles.rows.push(...fresh);
      if (!found.length) toast(t('subs.no_videos'), null, true);
      renderSubtitles();
      searchSubtitles(fresh);
      return;
    }
    if (state.view === 'tracks') {
      const found = await invoke('tracks_find', { paths });
      const known = new Set(state.tracks.rows.map((row) => row.path));
      const fresh = found.filter((path) => !known.has(path)).map((path) => ({ path, state: 'reading' }));
      state.tracks.rows.push(...fresh);
      if (!found.length) toast(t('trk.none'), null, true);
      renderTracks();
      readTracks(fresh);
      return;
    }
    if (state.view === 'archives') {
      const found = await invoke('archives_find', { paths });
      const known = new Set(state.archives.rows.map((row) => row.path));
      for (const path of found) if (!known.has(path)) state.archives.rows.push({ path, state: 'waiting' });
      if (!found.length) toast(t('arc.none'), null, true);
      renderArchives();
      return;
    }
    if (!isRename()) show('general');
    const mode = state.view;
    const files = await invoke('expand', { paths, recursive: $('recursive').checked, mode });
    state.files[mode] = unique([...state.files[mode], ...files]);
    refresh();
  } catch (error) {
    fail(error);
  }
}

const unique = (list) => [...new Set(list)];

// ---------- Subtitles ----------

function subtitleReason(error) {
  const code = String(error).split(':')[0];
  return hasText(`subs.why.${code}`) ? t(`subs.why.${code}`) : String(error);
}

// Asks for the offers of the given rows one after the other; the service allows only a few requests per second.
async function searchSubtitles(rows) {
  for (const row of rows) {
    if (!state.subtitles.rows.includes(row)) continue;
    try {
      row.offers = await invoke('subtitle_search', { path: row.path });
      // Offers for another title are only fetched when chosen by hand.
      row.pick = row.offers[0]?.fits ? 0 : -1;
      row.state = row.offers.length ? 'found' : 'none';
    } catch (error) {
      Object.assign(row, { state: 'failed', error: String(error) });
      // Without access the other files fare no better.
      if (/^subtitle_|^rate_limited/.test(row.error)) {
        for (const other of rows) if (other.state === 'searching') Object.assign(other, { state: 'failed', error: row.error });
        renderSubtitles();
        return;
      }
    }
    renderSubtitles();
    await new Promise((resolve) => setTimeout(resolve, 300));
  }
}

async function downloadSubtitles() {
  const box = state.subtitles;
  if (box.busy) return;
  box.busy = true;
  let saved = 0;
  let stopped = null;
  for (const row of box.rows) {
    if (row.state !== 'found' || row.pick < 0) continue;
    row.state = 'saving';
    renderSubtitles();
    try {
      const done = await invoke('subtitle_download', { path: row.path, found: row.offers[row.pick] });
      Object.assign(row, { state: 'done', saved: done.path });
      if (done.remaining !== null && done.remaining !== undefined) box.remaining = done.remaining;
      saved += 1;
    } catch (error) {
      Object.assign(row, { state: 'found', error: String(error) });
      if (/^subtitle_/.test(row.error)) {
        stopped = row.error;
        break;
      }
    }
  }
  box.busy = false;
  renderSubtitles();
  if (stopped) toast(subtitleReason(stopped), null, true);
  else toast(t(saved === 1 ? 'subs.toast_1' : 'subs.toast', { n: saved }) + (box.remaining === null ? '' : ` · ${t('subs.remaining', { n: box.remaining })}`));
}

function offerLabel(offer) {
  const marks = [offer.exact && t('subs.exact'), offer.hearing_impaired && t('subs.hi'), offer.machine && t('subs.machine')].filter(Boolean);
  return `${offer.language.toUpperCase()} · ${offer.release || t('subs.unnamed')}${marks.length ? ` · ${marks.join(', ')}` : ''}`;
}

function renderSubtitles() {
  const { rows, busy } = state.subtitles;
  $('subs-empty').hidden = rows.length > 0;
  $('subs-table').hidden = rows.length === 0;
  const hasKey = !!(state.settings.opensubtitles_key || '').trim();
  const wanted = (state.settings.subtitle_languages || state.settings.language || 'de').toUpperCase();
  $('subs-langs').textContent = hasKey ? t('subs.langs', { langs: wanted }) : t('subs.why.subtitle_key_missing');
  const ready = rows.filter((row) => row.state === 'found' && row.pick >= 0).length;
  $('subs-go').disabled = busy || ready === 0;
  $('subs-go').textContent = ready === 1 ? t('subs.go_1') : ready === 0 ? t('subs.go_0') : t('subs.go', { n: ready });
  $('subs-clear').disabled = busy;

  const body = $('subs-rows');
  body.replaceChildren();
  for (const row of rows) {
    const tr = el('tr', row.state === 'failed' ? 'row-no_match' : '');
    const name = el('td');
    name.append(el('div', 'name', baseName(row.path)), el('div', 'sub', dirName(row.path)));
    tr.append(name);
    const cell = el('td');
    if (row.state === 'searching') cell.append(el('span', 'sub', t('subs.searching')));
    else if (row.state === 'saving') cell.append(el('span', 'sub', t('subs.saving')));
    else if (row.state === 'none') cell.append(el('span', 'sub', t('subs.none')));
    else if (row.state === 'failed') cell.append(el('div', 'reason', subtitleReason(row.error)));
    else if (row.state === 'done') cell.append(el('div', 'name', baseName(row.saved)), el('div', 'sub', t('subs.saved')));
    else {
      const select = el('select', 'subs-pick');
      select.setAttribute('aria-label', t('subs.offer'));
      if (row.pick < 0) {
        const none = el('option', '', t('subs.choose'));
        none.value = '-1';
        none.selected = true;
        select.append(none);
      }
      row.offers.forEach((offer, index) => {
        const option = el('option', '', `${offer.fits ? '' : `${offer.title} · `}${offerLabel(offer)}`);
        option.value = String(index);
        option.selected = index === row.pick;
        select.append(option);
      });
      select.disabled = busy;
      select.addEventListener('change', () => {
        row.pick = Number(select.value);
        row.error = null;
        renderSubtitles();
      });
      cell.append(select);
      const offer = row.offers[row.pick];
      if (offer) cell.append(el('div', 'sub', `${offer.title ? `${offer.title} · ` : ''}${t('subs.count', { n: row.offers.length, d: offer.downloads })}`));
      else cell.append(el('div', 'sub', t('subs.unsure', { n: row.offers.length })));
      if (row.error) cell.append(el('div', 'reason', subtitleReason(row.error)));
    }
    tr.append(cell);
    body.append(tr);
  }
}

// ---------- Archives ----------

// Unpacks the waiting archives one after the other, so that each row shows how it went.
async function unpackArchives() {
  const box = state.archives;
  if (box.busy) return;
  box.busy = true;
  const password = $('arc-password').value || null;
  const remove = $('arc-remove').checked;
  for (const row of box.rows) {
    if (row.state === 'done') continue;
    row.state = 'working';
    renderArchives();
    try {
      const [outcome, removed] = await invoke('archive_extract', { path: row.path, output: box.output, password, remove });
      Object.assign(row, { state: 'done', outcome, removed, error: null });
    } catch (error) {
      Object.assign(row, { state: 'failed', error: String(error) });
    }
  }
  box.busy = false;
  renderArchives();
  const done = box.rows.filter((row) => row.state === 'done');
  const files = done.reduce((n, row) => n + row.outcome.files.length, 0);
  const failed = box.rows.length - done.length;
  toast(t(failed ? 'arc.toast_partial' : 'arc.toast', { n: files, a: done.length, f: failed }), null, failed > 0);
}

function archiveReason(code) {
  return hasText(`arc.why.${code}`) ? t(`arc.why.${code}`) : code;
}

function renderArchives() {
  const { rows, output, busy } = state.archives;
  $('arc-empty').hidden = rows.length > 0;
  $('arc-table').hidden = rows.length === 0;
  const button = $('arc-output');
  button.textContent = output ? t('output.set', { name: baseName(output) }) : t('arc.output_same');
  button.title = output ? `${output}\n${t('output.reset')}: Shift` : '';
  const open = rows.filter((row) => row.state !== 'done').length;
  $('arc-go').disabled = busy || open === 0;
  $('arc-go').textContent = open === 0 ? t('arc.go_0') : open === 1 ? t('arc.go_1') : t('arc.go', { n: open });
  $('arc-clear').disabled = busy;
  const files = rows.reduce((n, row) => n + (row.outcome?.files.length || 0), 0);
  $('arc-after').hidden = busy || files === 0;
  $('arc-rename').textContent = files === 1 ? t('arc.rename_1') : t('arc.rename', { n: files });

  const body = $('arc-rows');
  body.replaceChildren();
  for (const row of rows) {
    const tr = el('tr', row.state === 'failed' ? 'row-no_match' : '');
    const name = el('td');
    name.append(el('div', 'name', baseName(row.path)), el('div', 'sub', dirName(row.path)));
    tr.append(name);
    const result = el('td');
    if (row.state === 'waiting') result.append(el('span', 'sub', t('arc.waiting')));
    else if (row.state === 'working') result.append(el('span', 'sub', t('arc.working')));
    else if (row.state === 'failed') result.append(el('div', 'reason', archiveReason(row.error)));
    else {
      const n = row.outcome.files.length;
      result.append(el('div', 'name', t(n === 1 ? 'arc.done_1' : 'arc.done', { n, folder: row.outcome.folder })));
      if (row.removed) result.append(el('div', 'sub', t('arc.removed')));
      for (const skipped of row.outcome.skipped) {
        result.append(el('div', 'sub', `${skipped.path}: ${archiveReason(skipped.reason)}`));
      }
    }
    tr.append(result);
    body.append(tr);
  }
}

// ---------- Tracks ----------

const wantedFrom = (track) => ({ id: track.id, keep: true, default: track.default, forced: track.forced, language: track.language, name: track.name });

// Whether two files hold the same tracks: kinds, codecs and languages in the same order.
const sameTracks = (a, b) =>
  a.length === b.length && a.every((x, i) => x.id === b[i].id && x.kind === b[i].kind && x.codec === b[i].codec && x.language === b[i].language);

async function askTools() {
  if (state.tracks.tools !== undefined) return state.tracks.tools;
  try {
    state.tracks.tools = await invoke('tracks_tools');
  } catch {
    state.tracks.tools = null;
  }
  return state.tracks.tools;
}

async function renderToolsHelp() {
  const tools = await askTools();
  $('set-mkvtoolnix-help').textContent = tools
    ? t('settings.mkvtoolnix_found', { version: tools[1] || 'MKVToolNix', folder: tools[0] })
    : t('settings.mkvtoolnix_none');
}

// Asks for the folder the changed files are written to. Cancelling leaves the choice as it was.
async function pickTrackOutput() {
  const box = state.tracks;
  if (box.busy) return;
  const folder = await dialog.open({ directory: true, defaultPath: box.output || undefined });
  if (!folder || box.busy) return;
  box.output = box.lastOutput = folder;
  renderTracks();
}

// Reads the tracks of new files one after the other. The first file read becomes the model.
async function readTracks(rows) {
  if (!(await askTools())) {
    renderTracks();
    return;
  }
  for (const row of rows) {
    try {
      row.tracks = await invoke('tracks_read', { path: row.path });
      if (!state.tracks.model) setModel(row);
      row.state = 'ready';
    } catch (error) {
      Object.assign(row, { state: 'failed', error: String(error) });
    }
    classify(row);
    await planRow(row, currentPreset());
    renderTrackLanguages();
    renderTracks();
  }
}

// ---------- Track presets ----------

const presets = () => (state.settings.track_presets ||= []);
const currentPreset = () => presets()[state.tracks.preset] || null;
// Whether a row can be arranged: its tracks are read and it is not done or failed.
const arrangeable = (row) => row.tracks && (row.state === 'ready' || row.state === 'different');

function addPreset(preset) {
  presets().push(preset);
  state.tracks.preset = presets().length - 1;
  state.tracks.mode = 'preset';
  presetsChanged(true);
  $('trk-preset-name').focus();
  $('trk-preset-name').select();
}

let presetSave = null;
let planRun = 0;

// Saves the presets shortly after the last change and arranges the files anew.
function presetsChanged(redraw) {
  clearTimeout(presetSave);
  presetSave = setTimeout(() => saveSettings(true), 400);
  replan();
  if (redraw) renderTracks();
}

async function planRow(row, preset) {
  if (!preset || !arrangeable(row)) {
    row.plan = row.planError = null;
    return;
  }
  try {
    row.plan = await invoke('tracks_plan', { tracks: row.tracks, preset });
    row.planError = null;
  } catch (error) {
    row.plan = null;
    row.planError = String(error);
  }
}

// How the current preset arranges each file. A newer run makes an older one stop.
async function replan() {
  const run = ++planRun;
  const preset = currentPreset() && structuredClone(currentPreset());
  for (const row of state.tracks.rows) {
    await planRow(row, preset);
    if (run !== planRun) return;
  }
  renderTracks();
}

// The languages of the files read so far, offered in the rules' language fields.
function renderTrackLanguages() {
  const seen = new Set(['de', 'en', 'fr', 'it', 'es', 'ja']);
  for (const row of state.tracks.rows) for (const track of row.tracks || []) if (track.kind !== 'video' && track.language !== 'und') seen.add(track.language);
  $('trk-langs').replaceChildren(...[...seen].sort().map((language) => Object.assign(el('option'), { value: language })));
}

function renderTrackRules(kind) {
  const preset = currentPreset();
  const busy = state.tracks.busy;
  const rules = preset[kind];
  const box = $(`trk-rules-${kind}`);
  box.replaceChildren();
  box.append(el('h3', '', t(`trk.rules.${kind}`)));
  const list = el('ol', 'trk-rules');
  rules.forEach((rule, index) => {
    const li = el('li', `trk-rule${rule.drop ? ' dropped' : ''}`);
    li.append(el('span', 'trk-rule-num', String(index + 1)));
    const text = (key, cls) => {
      const input = el('input', cls);
      input.type = 'text';
      input.spellcheck = false;
      input.value = rule[key];
      input.placeholder = t(key === 'language' ? 'trk.rule_lang_any' : 'trk.rule_contains');
      input.ariaLabel = t(key === 'language' ? 'trk.rule_lang' : 'trk.rule_contains');
      input.disabled = busy;
      if (key === 'language') input.setAttribute('list', 'trk-langs');
      input.addEventListener('input', () => {
        rule[key] = input.value.trim();
        presetsChanged(false);
      });
      return input;
    };
    li.append(text('language', 'trk-lang'), text('contains', 'trk-contains'));
    const flags = el('div', 'trk-flags');
    const flag = (key, label) => {
      const wrap = el('label', 'check');
      const box = el('input');
      box.type = 'checkbox';
      box.checked = rule[key];
      box.disabled = busy;
      box.addEventListener('change', () => {
        rule[key] = box.checked;
        // One rule gives the default mark.
        if (key === 'default' && box.checked) rules.forEach((other) => other !== rule && (other.default = false));
        presetsChanged(true);
      });
      wrap.append(box, el('span', '', t(label)));
      return wrap;
    };
    flags.append(flag('default', 'trk.default'));
    if (kind === 'subtitles') flags.append(flag('forced', 'trk.forced'));
    flags.append(flag('drop', 'trk.rule_drop'));
    li.append(flags);
    const tools = el('div', 'trk-move');
    const button = (label, title, disabled, act) => {
      const b = el('button', 'x', label);
      b.type = 'button';
      b.title = b.ariaLabel = t(title);
      b.disabled = busy || disabled;
      b.addEventListener('click', act);
      return b;
    };
    const move = (by) => () => {
      [rules[index], rules[index + by]] = [rules[index + by], rules[index]];
      presetsChanged(true);
    };
    tools.append(
      button('\u2191', 'trk.up', index === 0, move(-1)),
      button('\u2193', 'trk.down', index === rules.length - 1, move(1)),
      button('\u00d7', 'trk.rule_remove', false, () => {
        rules.splice(index, 1);
        presetsChanged(true);
      }),
    );
    li.append(tools);
    list.append(li);
  });
  if (rules.length) box.append(list);
  else box.append(el('p', 'help', t('trk.rules_empty')));

  const foot = el('div', 'trk-rule-foot');
  const add = el('button', 'btn small', t('trk.rule_add'));
  add.type = 'button';
  add.disabled = busy;
  add.addEventListener('click', () => {
    rules.push({ language: '', contains: '', default: false, forced: false, drop: false });
    presetsChanged(true);
    box.querySelector('.trk-rule:last-child .trk-lang')?.focus();
  });
  const others = el('label', 'trk-others');
  const key = kind === 'audio' ? 'other_audio' : 'other_subtitles';
  const select = el('select');
  select.disabled = busy;
  for (const value of ['keep', 'drop']) select.append(Object.assign(el('option', '', t(`trk.others_${value}`)), { value }));
  select.value = preset[key];
  select.addEventListener('change', () => {
    preset[key] = select.value;
    presetsChanged(false);
  });
  others.append(el('span', '', t(`trk.others.${kind}`)), select);
  foot.append(add, others);
  box.append(foot);
}

function renderPresets() {
  const box = state.tracks;
  const list = presets();
  if (box.preset >= list.length) box.preset = Math.max(0, list.length - 1);
  const preset = currentPreset();
  const select = $('trk-preset');
  select.replaceChildren(...list.map((p, i) => Object.assign(el('option', '', p.name.trim() || t('trk.preset_untitled')), { value: String(i) })));
  select.value = String(box.preset);
  select.hidden = !preset;
  select.disabled = box.busy;
  $('trk-preset-delete').hidden = !preset;
  $('trk-preset-delete').disabled = box.busy;
  $('trk-preset-new').disabled = box.busy;
  $('trk-preset-from').disabled = box.busy || !box.model;
  $('trk-preset-from').title = box.model ? '' : t('trk.preset_from_none');
  $('trk-preset-none').hidden = !!preset;
  $('trk-preset-edit').hidden = !preset;
  if (!preset) return;
  const name = $('trk-preset-name');
  if (document.activeElement !== name) name.value = preset.name;
  name.disabled = box.busy;
  // Redrawing the rules while one of their fields is being typed in would take the focus away.
  const typing = document.activeElement?.closest?.('.trk-rule-col') && document.activeElement.type === 'text';
  if (!typing) {
    renderTrackRules('audio');
    renderTrackRules('subtitles');
  }
}

// What the plan does to a file, in a few words per kind.
function planLines(row) {
  const { plan, tracks } = row;
  const lines = [];
  for (const kind of ['audio', 'subtitles']) {
    const kept = plan.layout
      .filter((w) => w.keep)
      .map((w) => [w, tracks.find((x) => x.id === w.id)])
      .filter(([, x]) => x && x.kind === kind)
      .map(([w]) => {
        const marks = [w.default && t('trk.mark_default'), w.forced && t('trk.mark_forced')].filter(Boolean);
        return marks.length ? `${w.language} (${marks.join(', ')})` : w.language;
      });
    if (tracks.some((x) => x.kind === kind)) lines.push(t(`trk.plan_${kind}`, { list: kept.join(', ') || t('trk.plan_none') }));
  }
  return lines;
}

function classify(row) {
  const model = state.tracks.model;
  if (!row.tracks || !model || row.state === 'done' || row.state === 'failed') return;
  row.state = sameTracks(model.tracks, row.tracks) ? 'ready' : 'different';
}

function setModel(row) {
  state.tracks.model = { path: row.path, tracks: row.tracks };
  state.tracks.layout = row.tracks.map(wantedFrom);
  for (const other of state.tracks.rows) classify(other);
}

// Whether the layout needs each file written anew: a track moved or removed.
function needsRemux() {
  const { model, layout } = state.tracks;
  return layout.some((w, i) => !w.keep || w.id !== model.tracks[i].id);
}

function layoutChanges() {
  const { model, layout } = state.tracks;
  if (!model) return false;
  if (needsRemux()) return true;
  return layout.some((w) => {
    const track = model.tracks.find((x) => x.id === w.id);
    return w.default !== track.default || w.forced !== track.forced || w.language.trim() !== track.language || w.name.trim() !== track.name;
  });
}

function moveTrack(index, by) {
  const layout = state.tracks.layout;
  const to = index + by;
  if (to < 0 || to >= layout.length) return;
  [layout[index], layout[to]] = [layout[to], layout[index]];
  renderTracks();
  // Keep the focus on the button that was used, so a track can be moved several places by key.
  const button = $('trk-list').children[to]?.querySelector(by < 0 ? '.trk-up' : '.trk-down');
  (button && !button.disabled ? button : $('trk-list').children[to]?.querySelector('button:not(:disabled)'))?.focus();
}

function trackProgress(progress) {
  const row = state.tracks.rows.find((r) => r.path === progress.path);
  if (!row || row.state !== 'working') return;
  row.percent = progress.percent;
  renderTracks();
}

// Changes the files one after the other, so that each row shows how it went.
async function applyTracks() {
  const box = state.tracks;
  const byPreset = box.mode === 'preset';
  const preset = byPreset && currentPreset() && structuredClone(currentPreset());
  if (box.busy || (byPreset ? !preset : !box.model)) return;
  box.busy = true;
  const layout = box.layout.map((w) => ({ ...w, language: w.language.trim(), name: w.name.trim() }));
  // One history entry for the whole batch, so that one click takes it all back.
  let run = null;
  for (const row of box.rows) {
    if (byPreset ? !(arrangeable(row) && row.plan?.changes) : row.state !== 'ready') continue;
    Object.assign(row, { state: 'working', percent: null });
    renderTracks();
    try {
      const result = byPreset
        ? await invoke('tracks_apply_preset', { path: row.path, preset, output: box.output, run })
        : await invoke('tracks_apply', { path: row.path, model: box.model.tracks, layout, output: box.output, run });
      const outcome = box.output && result.outcome === 'unchanged' ? 'copied' : result.outcome;
      run = result.run || run;
      const target = box.output ? `${box.output}/${baseName(row.path)}` : row.path;
      Object.assign(row, { state: 'done', outcome, target, error: null });
    } catch (error) {
      Object.assign(row, { state: 'failed', error: String(error) });
    }
  }
  box.busy = false;
  renderTracks();
  const done = box.rows.filter((row) => row.state === 'done').length;
  const failed = box.rows.filter((row) => row.state === 'failed').length;
  toast(t(failed ? 'trk.toast_partial' : 'trk.toast', { n: done, f: failed }), run, failed > 0);
}

function trackReason(code) {
  return hasText(`trk.why.${code}`) ? t(`trk.why.${code}`) : code;
}

function trackInfo(track) {
  const bits = [track.codec];
  if (track.channels) bits.push(track.channels === 6 ? '5.1' : track.channels === 8 ? '7.1' : `${track.channels} ch`);
  return bits.join(', ');
}

function renderTrackList() {
  const { model, layout, busy } = state.tracks;
  const list = $('trk-list');
  list.replaceChildren();
  const kept = layout.filter((w) => w.keep).length;
  $('trk-all').checked = kept === layout.length;
  $('trk-all').indeterminate = kept > 0 && kept < layout.length;
  $('trk-all').disabled = busy;
  $('trk-all-count').textContent = t('trk.all_count', { n: kept, total: layout.length });
  layout.forEach((wanted, index) => {
    const track = model.tracks.find((x) => x.id === wanted.id);
    const was = model.tracks.indexOf(track);
    const li = el('li', `trk-item${wanted.keep ? '' : ' dropped'}`);

    const pos = el('div', 'trk-pos');
    const number = el('span', 'trk-num', String(index + 1));
    if (was !== index && wanted.keep) number.classList.add('changed');
    pos.append(number);
    if (was !== index && wanted.keep) pos.append(el('span', 'sub', t('trk.was', { n: was + 1 })));
    li.append(pos);

    const move = el('div', 'trk-move');
    const up = el('button', 'x trk-up', '\u2191');
    up.type = 'button';
    up.title = up.ariaLabel = t('trk.up');
    up.disabled = busy || index === 0;
    up.addEventListener('click', () => moveTrack(index, -1));
    const down = el('button', 'x trk-down', '\u2193');
    down.type = 'button';
    down.title = down.ariaLabel = t('trk.down');
    down.disabled = busy || index === layout.length - 1;
    down.addEventListener('click', () => moveTrack(index, 1));
    move.append(up, down);
    li.append(move);

    const what = el('div', 'trk-what');
    const kind = el('div', 'trk-kind');
    const keep = el('input');
    keep.type = 'checkbox';
    keep.checked = wanted.keep;
    keep.disabled = busy;
    keep.title = keep.ariaLabel = t('trk.keep');
    keep.addEventListener('change', () => {
      wanted.keep = keep.checked;
      renderTracks();
    });
    kind.append(keep, el('span', '', t(`trk.kind.${track.kind}`)));
    what.append(kind, el('div', 'sub', wanted.keep ? trackInfo(track) : t('trk.removed')));
    li.append(what);

    const text = (key, value, cls) => {
      const input = el('input', cls);
      input.type = 'text';
      input.spellcheck = false;
      input.value = value;
      input.placeholder = input.ariaLabel = t(`trk.${key}`);
      input.disabled = busy || !wanted.keep;
      const mark = () => input.classList.toggle('changed', input.value.trim() !== track[key === 'lang' ? 'language' : 'name']);
      mark();
      input.addEventListener('input', () => {
        wanted[key === 'lang' ? 'language' : 'name'] = input.value;
        mark();
        renderTrackSummary();
      });
      return input;
    };
    li.append(text('lang', wanted.language, 'trk-lang'), text('name', wanted.name, 'trk-name'));

    const flags = el('div', 'trk-flags');
    const flag = (key) => {
      const label = el('label', 'check');
      const box = el('input');
      box.type = 'checkbox';
      box.checked = wanted[key];
      box.disabled = busy || !wanted.keep;
      if (wanted[key] !== track[key]) label.classList.add('changed');
      box.addEventListener('change', () => {
        wanted[key] = box.checked;
        // One default per kind: marking one clears the others.
        if (key === 'default' && box.checked) {
          for (const other of layout) {
            const otherTrack = model.tracks.find((x) => x.id === other.id);
            if (other !== wanted && otherTrack.kind === track.kind) other.default = false;
          }
        }
        renderTracks();
      });
      label.append(box, el('span', '', t(`trk.${key}`)));
      return label;
    };
    if (track.kind !== 'video') flags.append(flag('default'));
    if (track.kind === 'subtitles') flags.append(flag('forced'));
    li.append(flags);
    list.append(li);
  });
}

function trackGoText(open) {
  const key = state.tracks.output ? 'trk.write' : 'trk.go';
  return open === 0 ? t(`${key}_0`) : open === 1 ? t(`${key}_1`) : t(key, { n: open });
}

function renderTrackSummary() {
  const box = state.tracks;
  if (box.mode === 'preset') {
    const open = box.rows.filter((row) => arrangeable(row) && row.plan?.changes).length;
    $('trk-go').disabled = box.busy || open === 0;
    $('trk-go').textContent = trackGoText(open);
    $('trk-reset').hidden = true;
    return;
  }
  const changes = layoutChanges();
  const nothing = !box.layout.some((w) => w.keep);
  $('trk-how').textContent = box.model && nothing ? t('trk.why.nothing_kept') : !changes ? t('trk.how_same') : needsRemux() ? t('trk.how_remux') : t(box.output ? 'trk.how_edit_folder' : 'trk.how_edit');
  $('trk-how').classList.toggle('warn', changes && needsRemux());
  const open = box.rows.filter((row) => row.state === 'ready').length;
  $('trk-go').disabled = box.busy || open === 0 || !changes || nothing;
  $('trk-go').textContent = trackGoText(open);
  $('trk-reset').hidden = !changes;
  $('trk-reset').disabled = box.busy;
  $('trk-save-preset').disabled = box.busy;
}

function renderTracks() {
  const box = state.tracks;
  const { rows, output, busy, model } = box;
  $('trk-missing').hidden = box.tools !== null;
  $('trk-missing').textContent = t('trk.missing');
  $('trk-empty').hidden = rows.length > 0;
  $('trk-table').hidden = rows.length === 0;
  $('trk-replace').setAttribute('aria-checked', String(!output));
  $('trk-elsewhere').setAttribute('aria-checked', String(Boolean(output)));
  for (const id of ['trk-replace', 'trk-elsewhere', 'trk-output']) $(id).disabled = busy;
  $('trk-output').hidden = !output;
  $('trk-output').textContent = output || '';
  $('trk-output').title = output ? `${output}\n${t('trk.target_change')}` : '';
  $('trk-target-help').textContent = t(output ? 'trk.target_folder_help' : 'trk.target_replace_help');
  $('trk-clear').disabled = busy;
  const byPreset = box.mode === 'preset';
  document.querySelectorAll('#trk-modes .trk-mode').forEach((b) => {
    b.setAttribute('aria-checked', String(b.dataset.mode === box.mode));
    b.disabled = busy;
  });
  $('trk-mode-help').textContent = t(byPreset ? 'trk.mode_preset_help' : 'trk.mode_hand_help');
  $('trk-presets').hidden = !byPreset;
  if (byPreset) renderPresets();
  $('trk-panel').hidden = !model || byPreset;
  if (model && !byPreset) {
    $('trk-model').textContent = t('trk.model', { name: baseName(model.path) });
    renderTrackList();
  }
  renderTrackSummary();
  const done = rows.filter((row) => row.state === 'done').length;
  $('trk-after').hidden = busy || done === 0;
  $('trk-rename').textContent = done === 1 ? t('trk.rename_1') : t('trk.rename', { n: done });

  const body = $('trk-rows');
  body.replaceChildren();
  for (const row of rows) {
    const tr = el('tr', row.state === 'failed' || (row.state === 'different' && !byPreset) ? 'row-no_match' : '');
    const name = el('td');
    name.append(el('div', 'name', baseName(row.path)), el('div', 'sub', dirName(row.path)));
    tr.append(name);
    const result = el('td');
    if (row.state === 'reading') result.append(el('span', 'sub', t('trk.reading')));
    else if (byPreset && arrangeable(row)) {
      if (row.planError) {
        tr.className = 'row-no_match';
        result.append(el('div', 'reason', trackReason(row.planError)));
      } else if (!row.plan) {
        if (currentPreset()) result.append(el('span', 'sub', t('trk.reading')));
      }
      else if (!row.plan.changes) result.append(el('span', 'sub', t(output ? 'trk.plan_same_folder' : 'trk.plan_same')));
      else {
        const dropped = row.plan.layout.filter((w) => !w.keep).length;
        const lines = planLines(row);
        for (const line of lines) result.append(el('div', 'name', line));
        const notes = [dropped && t('trk.plan_dropped', { n: dropped }), row.plan.remux && t('trk.plan_remux')].filter(Boolean);
        if (notes.length) result.append(el('div', 'sub', notes.join(', ')));
      }
      if (row.plan?.missing.length) result.append(el('div', 'sub trk-missing-rule', t('trk.plan_missing', { list: row.plan.missing.map((m) => m.rule).join(', ') })));
    } else if (row.state === 'ready') result.append(el('span', 'sub', model && row.path === model.path ? t('trk.is_model') : t('trk.ready')));
    else if (row.state === 'working') result.append(el('span', 'sub', row.percent == null ? t('trk.working') : t('trk.writing', { n: row.percent })));
    else if (row.state === 'done') result.append(el('div', 'name', t(`trk.done.${row.outcome}`)));
    else {
      result.append(el('div', 'reason', trackReason(row.state === 'different' ? 'different_tracks' : row.error)));
      if (row.state === 'different' && !busy) {
        const take = el('button', 'btn small', t('trk.as_model'));
        take.type = 'button';
        take.addEventListener('click', () => {
          setModel(row);
          renderTracks();
        });
        result.append(take);
      }
    }
    tr.append(result);
    body.append(tr);
  }
}

// ---------- Updates ----------

// Looks for a newer version. `quiet` is the look at start: it speaks up only when there is one.
async function checkUpdate(quiet) {
  if (state.update.busy) return;
  state.update = { busy: 'check', found: null, error: null, checked: false };
  renderUpdate();
  try {
    const info = await invoke('update_check');
    state.update = { busy: null, found: info.version ? info : null, error: null, checked: true };
    if (quiet && info.version) updateToast(state.update.found);
  } catch (error) {
    state.update = { busy: null, found: null, error: quiet ? null : String(error), checked: false };
  }
  renderUpdate();
}

async function installUpdate() {
  if (state.update.busy || !state.update.found) return;
  state.update.busy = 'install';
  state.update.percent = null;
  renderUpdate();
  try {
    // The app ends and starts again from here; on Windows the installer takes over.
    await invoke('update_install');
  } catch (error) {
    // The version found is used up; the next search finds it again.
    state.update = { busy: null, found: null, error: String(error), checked: false };
    renderUpdate();
  }
}

// The note at start that a newer version is there. A click on it starts the update
// (or opens the release page for a copy that cannot replace itself) and shows the
// settings, where the progress is reported.
function updateToast(found) {
  const run = () => {
    show('settings');
    if (found.manual) invoke('open_releases').catch(fail);
    else installUpdate();
  };
  toast(t(found.manual ? 'update.toast_manual' : 'update.toast', { v: found.version }), null, false, {
    label: t(found.manual ? 'update.page' : 'update.toast_install'),
    run,
    whole: true,
    keep: 30000,
  });
}

function updateProgress(progress) {
  if (state.update.busy !== 'install') return;
  state.update.percent = progress.total ? Math.min(100, Math.round((progress.done / progress.total) * 100)) : null;
  renderUpdate();
}

function renderUpdate() {
  const { busy, found, error, checked, percent } = state.update;
  const install = $('update-install');
  $('update-check').disabled = !!busy;
  install.hidden = !found || found.manual;
  install.disabled = !!busy;
  if (found) install.textContent = t('update.install', { v: found.version });
  $('update-page').hidden = !found;
  let status = '';
  if (busy === 'check') status = t('update.checking');
  else if (busy === 'install') status = percent === null || percent === undefined ? t('update.loading') : t('update.loading_n', { n: percent });
  else if (error) status = t('update.failed', { msg: /release JSON|update_no_release|http_|offline/.test(error) ? t('update.unreachable') : /signature/i.test(error) ? t('update.bad_signature') : error });
  else if (found) status = t(found.manual ? 'update.found_manual' : 'update.found', { v: found.version, c: found.current }) + (found.beta ? ' ' + t('update.found_beta') : '');
  else if (checked) status = t('update.latest');
  $('update-status').textContent = status;
}

// ---------- Running in the background ----------

function nameTray() {
  invoke('tray_labels', { open: t('tray.open'), quit: t('tray.quit') }).catch(() => {});
  // An entry in the Explorer menu that is switched on takes the current name and language.
  invoke('context_menu_get')
    .then((on) => on && invoke('context_menu_set', { enabled: true, label: t('menu.label') }))
    .catch(() => {});
}

function renderBackground() {
  const on = !!state.settings.background;
  $('set-background').checked = on;
  $('set-autostart').disabled = !on;
  invoke('autostart_get').then((auto) => {
    $('set-autostart-field').hidden = auto === null;
    $('set-autostart').checked = auto === true;
  });
}

// ---------- Watched folders ----------

/// The app has looked through the watched folders.
function watched(passes) {
  state.watched = passes;
  if (state.view === 'settings') renderWatches();
  const done = passes.filter((p) => p.done.length);
  if (!done.length) return;
  const n = done.reduce((sum, p) => sum + p.done.length, 0);
  for (const pass of done) {
    if (pass.done.some((c) => c.from === c.to)) continue;
    const moved = new Map(pass.done.map((c) => [c.from, c.to]));
    for (const mode of MODES) state.files[mode] = state.files[mode].map((f) => moved.get(f) || f);
  }
  toast(t('toast.watch', { n }), done.length === 1 ? done[0].history_id : null);
  if (isRename()) refresh();
  else if (state.view === 'history') renderHistory();
}

function renderWatches() {
  const box = $('watch-list');
  box.replaceChildren();
  const watches = state.settings.watches || [];
  const save = async () => {
    await saveSettings(false);
    renderWatches();
  };
  const select = (options, value, label, change) => {
    const node = el('select');
    node.setAttribute('aria-label', label);
    for (const [key, text] of options) {
      const option = el('option', null, text);
      option.value = key;
      node.append(option);
    }
    node.value = value;
    node.addEventListener('change', () => change(node.value));
    return node;
  };
  watches.forEach((watch, index) => {
    const card = el('div', 'watch');
    card.append(el('div', 'watch-path', watch.folder));

    const row = el('div', 'watch-row');
    const on = el('label', 'check');
    const box2 = el('input');
    box2.type = 'checkbox';
    box2.checked = watch.enabled !== false;
    box2.addEventListener('change', () => {
      watch.enabled = box2.checked;
      save();
    });
    on.append(box2, el('span', null, t('watch.on')));
    row.append(on);
    row.append(
      select(['movie', 'series', 'music', 'photo'].map((m) => [m, t(`nav.${m}`)]), watch.mode, t('watch.mode'), (value) => {
        watch.mode = value;
        save();
      }),
      select(['move', 'copy', 'hardlink'].map((a) => [a, t(`action.${a}`)]), watch.action, t('watch.action'), (value) => {
        watch.action = value;
        save();
      }),
    );
    const target = el('button', 'btn small', watch.output ? t('output.set', { name: baseName(watch.output) }) : t('output.same'));
    target.type = 'button';
    target.title = watch.output ? `${watch.output}\n${t('output.reset')}: Shift` : '';
    target.addEventListener('click', async (event) => {
      if (event.shiftKey) watch.output = null;
      else watch.output = (await dialog.open({ directory: true })) || null;
      save();
    });
    row.append(target);
    const unpack = el('label', 'check');
    const unpackBox = el('input');
    unpackBox.type = 'checkbox';
    unpackBox.checked = !!watch.unpack;
    unpackBox.addEventListener('change', () => {
      watch.unpack = unpackBox.checked;
      save();
    });
    unpack.append(unpackBox, el('span', null, t('watch.unpack')));
    row.append(unpack, el('span', 'spacer'));
    const remove = el('button', 'btn small', t('watch.remove'));
    remove.type = 'button';
    remove.addEventListener('click', () => {
      watches.splice(index, 1);
      save();
    });
    row.append(remove);
    card.append(row);

    const pass = (state.watched || []).find((p) => p.folder === watch.folder);
    const line = el('div', 'watch-state');
    if (watch.enabled === false) {
      line.textContent = t('watch.off');
    } else if (!pass) {
      line.textContent = t('watch.soon');
    } else if (pass.error && pass.error !== 'offline') {
      line.classList.add('bad');
      const known = ['folder_missing', 'missing_api_key', 'api_key_rejected', 'rate_limited'].includes(pass.error);
      line.textContent = known ? t(`watch.error.${pass.error}`) : pass.error;
    } else if (pass.waiting.length) {
      line.classList.add('attention');
      line.append(el('span', null, t('watch.waiting', { n: pass.waiting.length })));
      line.title = pass.waiting.map((w) => `${baseName(w.path)}: ${explain(w.reason)}`).join('\n');
      const open = el('button', 'btn small', t('watch.open'));
      open.type = 'button';
      open.addEventListener('click', () => {
        show(watch.mode);
        // What is confirmed there goes where the watched folder sends its files.
        state.output = watch.output || null;
        $('action').value = watch.action;
        renderOutput();
        addPaths(pass.waiting.map((w) => w.path));
      });
      line.append(open);
    } else if (pass.error === 'offline') {
      line.textContent = t('watch.error.offline');
    } else if (pass.arriving) {
      line.textContent = t('watch.arriving', { n: pass.arriving });
    } else {
      line.textContent = t('watch.idle');
    }
    card.append(line);
    // Archives that could not be unpacked have a line of their own: they are not renamed, so "show" does not fit.
    if (watch.enabled !== false && pass?.archives?.length) {
      const packed = el('div', 'watch-state bad');
      packed.textContent = pass.archives
        .map((a) => `${baseName(a.path)}: ${a.reason === 'needs_password' ? t('arc.watch_password') : archiveReason(a.reason)}`)
        .join(' · ');
      card.append(packed);
    }
    box.append(card);
  });
}

// ---------- Preview ----------

async function refresh() {
  if (!isRename()) return;
  const mode = state.view;
  const files = state.files[mode];
  const run = ++state.previewRun;
  $('template-error').hidden = true;

  if (!files.length) {
    state.items = [];
    state.groups = [];
    renderRows();
    return;
  }
  // Show the files at once; names follow when the lookup answers.
  if (state.items.length !== files.length || state.items.some((item, i) => item.source !== files[i])) {
    state.items = files.map((source) => ({ source, target: null, status: 'pending', detail: '', matched: '', group: '' }));
    state.groups = [];
  }
  $('rename-table').classList.add('loading');
  renderRows();
  $('summary').textContent = t('summary.loading');
  $('go').disabled = true;

  try {
    const plan = await invoke('preview', {
      request: {
        mode,
        files,
        template: $('template').value,
        rules: mode === 'general' ? state.rules : [],
        output: state.output,
        source: $('source').value,
        language: state.settings.language || 'en',
        query: state.query[mode] || null,
        picks: state.picks[mode] || {},
        episodes: mode === 'series' ? state.episodePicks : {},
      },
    });
    if (run !== state.previewRun) return;
    state.items = plan.items;
    state.groups = plan.groups;
  } catch (error) {
    if (run !== state.previewRun) return;
    const message = String(error).replace(/^(template|rule): /, '');
    $('template-error').textContent = message;
    $('template-error').hidden = false;
    state.items = files.map((source) => ({ source, target: null, status: 'pending', detail: '', matched: '', group: '' }));
    state.groups = [];
  }
  $('rename-table').classList.remove('loading');
  renderRows();
}

function shownTarget(item) {
  const sep = item.source.includes('\\') ? '\\' : '/';
  const home = dirName(item.source) + sep;
  if (item.target.startsWith(home)) return item.target.slice(home.length);
  if (state.output && item.target.startsWith(state.output + sep)) return item.target.slice(state.output.length + 1);
  return item.target;
}

function explain(detail) {
  const [code, rest] = detail.split(/:(.*)/s);
  const key = `detail.${code}`;
  return hasText(key) ? t(key, { rest: rest || '' }) : detail;
}

// Marks the words a rename adds: everything in the new name that the old name did not contain.
function markedName(oldName, newPath) {
  const span = el('div', 'name new');
  const cut = Math.max(newPath.lastIndexOf('/'), newPath.lastIndexOf('\\'));
  if (cut >= 0) span.append(el('span', 'dir', newPath.slice(0, cut + 1)));
  const file = newPath.slice(cut + 1);
  const dot = file.lastIndexOf('.');
  const stem = dot > 0 ? file.slice(0, dot) : file;
  const ext = dot > 0 ? file.slice(dot) : '';
  const known = new Set(oldName.toLowerCase().split(/[^\p{L}\p{N}]+/u).filter(Boolean));
  for (const part of stem.split(/([^\p{L}\p{N}]+)/u)) {
    if (!part) continue;
    const isWord = /[\p{L}\p{N}]/u.test(part);
    if (isWord && !known.has(part.toLowerCase())) span.append(el('mark', '', part));
    else span.append(part);
  }
  span.append(ext);
  return span;
}

// ---------- Matches ----------

const NO_MATCH_WITH_CHOICE = ['no_match', 'no_episode', 'not_found'];

function choiceName(choice) {
  return choice.year ? `${choice.title} (${choice.year})` : choice.title;
}

// The line under a new name that says what the file was matched to and opens the list of matches.
// Files of one group that follow each other share the line of the first.
function matchLine(item, previous) {
  const group = item.group && state.groups.find((g) => g.key === item.group);
  if (!group) return null;
  const kind = (i) => (i.status === 'no_match' ? i.detail : i.status === 'unsure' ? 'unsure' : 'matched');
  const repeated = previous && previous.group === item.group && kind(previous) === kind(item);
  if (repeated && !(state.chooser?.key === group.key && state.chooser.source === item.source)) return null;
  if (item.status === 'no_match' && !NO_MATCH_WITH_CHOICE.includes(item.detail)) return null;
  if (item.status === 'pending') return null;

  const chosen = group.choices.find((c) => c.id === group.chosen);
  const others = group.choices.length - (chosen ? 1 : 0);
  let label;
  if (item.status === 'no_match' || !chosen) label = t(group.choices.length ? 'match.choose' : 'match.search');
  else if (item.status === 'unsure') label = t('match.unsure', { name: choiceName(chosen) });
  else if (others === 0) label = t('match.only', { name: choiceName(chosen) });
  else label = t(others === 1 ? 'match.more_1' : 'match.more', { name: choiceName(chosen), n: others });

  const open = state.chooser?.key === group.key && state.chooser.source === item.source;
  const wrap = el('div', 'match');
  const toggle = el('button', 'match-toggle', label);
  toggle.type = 'button';
  toggle.setAttribute('aria-expanded', String(open));
  toggle.addEventListener('click', () => {
    state.chooser = open ? null : { key: group.key, source: item.source, focus: false };
    state.episodePicker = null;
    renderRows();
  });
  wrap.append(toggle);
  if (open) wrap.append(chooser(group));
  return wrap;
}

// ---------- Episodes ----------

const EPISODE_BY_HAND = ['no_episode', 'no_episode_number', 'specials_need_tmdb'];

function episodeCode(season, number) {
  const two = (n) => String(n).padStart(2, '0');
  return `S${two(season)}E${two(number)}`;
}

function listKey(id) {
  return `${$('source').value}:${state.settings.language || 'en'}:${id}`;
}

// The line under a series file that opens the episode list, to assign an episode by hand.
// A subtitle beside its video has none: it takes the episode of the video.
function episodeLine(item) {
  if (state.view !== 'series' || item.follows) return null;
  const group = item.group && state.groups.find((g) => g.key === item.group);
  const id = item.episode?.series ?? group?.chosen;
  if (!id) return null;
  const unmatched = item.status === 'no_match' && EPISODE_BY_HAND.includes(item.detail);
  if (!item.episode && !unmatched) return null;

  const byHand = item.source in state.episodePicks;
  const open = state.episodePicker?.source === item.source;
  const wrap = el('div', 'match episode');
  const toggle = el('button', 'match-toggle', t(unmatched ? 'episode.choose' : byHand ? 'episode.by_hand' : 'episode.change'));
  toggle.type = 'button';
  toggle.setAttribute('aria-expanded', String(open));
  toggle.addEventListener('click', () => {
    state.episodePicker = open ? null : { source: item.source, id, season: item.episode?.season ?? null };
    state.chooser = null;
    renderRows();
  });
  wrap.append(toggle);
  if (open) wrap.append(episodePicker(item));
  return wrap;
}

// All seasons and episodes of the series. The one that is taken is assigned to this file alone.
function episodePicker(item) {
  const picker = state.episodePicker;
  const form = el('form', 'chooser');
  const key = listKey(picker.id);
  const list = state.episodeLists[key];
  if (list === undefined) {
    form.append(el('p', 'chooser-none', t('episode.loading')));
    invoke('episodes', { source: $('source').value, language: state.settings.language || 'en', id: picker.id })
      .then((episodes) => (state.episodeLists[key] = episodes))
      .catch((error) => (state.episodeLists[key] = String(error)))
      .then(() => {
        if (typeof state.episodeLists[key] === 'string') setTimeout(() => delete state.episodeLists[key], 0);
        if (state.episodePicker === picker) renderRows();
      });
    return form;
  }
  if (typeof list === 'string' || !list.length) {
    form.append(el('p', 'chooser-none', typeof list === 'string' ? explain(list) : t('episode.none')));
    return form;
  }

  const seasons = [...new Set(list.map((e) => e.season))];
  if (!seasons.includes(picker.season)) picker.season = seasons.find((s) => s > 0) ?? seasons[0];
  const head = el('div', 'chooser-search');
  const select = el('select');
  select.setAttribute('aria-label', t('episode.season'));
  for (const season of seasons) {
    const count = list.filter((e) => e.season === season).length;
    const option = el('option', '', `${season === 0 ? t('episode.specials') : t('episode.season_n', { n: season })} (${count})`);
    option.value = String(season);
    option.selected = season === picker.season;
    select.append(option);
  }
  select.addEventListener('change', () => {
    picker.season = Number(select.value);
    renderRows();
  });
  head.append(select);
  const group = state.groups.find((g) => g.key === item.group);
  const chosen = group?.choices.find((c) => c.id === picker.id);
  head.append(exportButton(t('episode.export'), chosen ? chosen.title : group?.title || '', list));
  form.append(head);

  // Episodes that other files of the list already hold.
  const taken = new Map();
  for (const other of state.items) {
    if (other === item || other.follows || other.episode?.series !== picker.id) continue;
    for (let n = other.episode.number; n <= other.episode.last; n += 1) taken.set(`${other.episode.season}:${n}`, baseName(other.source));
  }
  const rows = el('div', 'chooser-list');
  rows.setAttribute('role', 'radiogroup');
  for (const episode of list.filter((e) => e.season === picker.season)) {
    const label = el('label', 'choice');
    const radio = el('input');
    radio.type = 'radio';
    radio.name = 'episode';
    radio.value = String(episode.number);
    radio.checked = item.episode?.season === episode.season && item.episode.number === episode.number;
    label.append(radio, el('span', 'code', episodeCode(episode.season, episode.number)), el('span', '', episode.title || t('episode.untitled')));
    const holder = taken.get(`${episode.season}:${episode.number}`);
    const more = [episode.airdate, holder && t('episode.taken', { name: holder })].filter(Boolean).join(' · ');
    if (more) label.append(el('span', 'dim', more));
    rows.append(label);
  }
  form.append(rows);

  const foot = el('div', 'chooser-foot');
  foot.append(el('span', '', t('episode.one_file')));
  if (item.source in state.episodePicks) {
    const reset = el('button', 'btn small quiet', t('chooser.reset'));
    reset.type = 'button';
    reset.addEventListener('click', () => {
      delete state.episodePicks[item.source];
      state.episodePicker = null;
      refresh();
    });
    foot.append(reset);
  }
  const apply = el('button', 'btn small primary', t('chooser.apply'));
  apply.type = 'submit';
  foot.append(apply);
  form.append(foot);
  form.addEventListener('submit', (event) => {
    event.preventDefault();
    const checked = form.querySelector('input[name="episode"]:checked');
    if (!checked) return;
    state.episodePicks[item.source] = { season: picker.season, number: Number(checked.value) };
    state.episodePicker = null;
    refresh();
  });
  return form;
}

// Asks where to save an episode list and writes it; the file ending chooses the format.
async function exportEpisodes(series, episodes, suffix) {
  const first = state.files.series[0];
  const safe = `${series}${suffix || ''}`.replace(/[<>:"/\\|?*]/g, ' ').replace(/ +/g, ' ').trim();
  try {
    const path = await dialog.save({
      defaultPath: `${first ? `${dirName(first)}/` : ''}${safe}.csv`,
      filters: [
        { name: 'CSV', extensions: ['csv'] },
        { name: 'JSON', extensions: ['json'] },
        { name: 'Markdown', extensions: ['md'] },
        { name: 'Text', extensions: ['txt'] },
      ],
    });
    if (!path) return;
    await invoke('episodes_export', { path, series, episodes });
    toast(t('episode.exported', { n: episodes.length, name: baseName(path) }));
  } catch (error) {
    fail(error);
  }
}

function exportButton(label, series, episodes, suffix) {
  const button = el('button', 'btn small quiet', label);
  button.type = 'button';
  button.addEventListener('click', () => exportEpisodes(series, episodes, suffix));
  return button;
}

// Under the list: per series, the broadcast episodes that are not among the files.
function renderMissing() {
  const box = $('missing');
  box.replaceChildren();
  const groups = state.view === 'series' ? state.groups.filter((g) => g.missing?.length) : [];
  box.hidden = !groups.length;
  for (const group of groups) {
    const chosen = group.choices.find((c) => c.id === group.chosen);
    const name = chosen ? choiceName(chosen) : group.title;
    const n = group.missing.length;
    const details = el('details');
    details.open = state.missingOpen.has(group.key);
    details.addEventListener('toggle', () => {
      if (details.open) state.missingOpen.add(group.key);
      else state.missingOpen.delete(group.key);
    });
    details.append(el('summary', '', t(n === 1 ? 'missing.summary_1' : 'missing.summary', { name, n })));
    const list = el('ul');
    for (const episode of group.missing) {
      const line = el('li');
      line.append(el('span', 'code', episodeCode(episode.season, episode.number)), ' ', episode.title || t('episode.untitled'));
      if (episode.airdate) line.append(el('span', 'dim', ` · ${episode.airdate}`));
      list.append(line);
    }
    const help = el('p', 'help', `${t('missing.help')} `);
    help.append(exportButton(t('missing.export'), chosen ? chosen.title : group.title, group.missing, ` - ${t('missing.suffix')}`));
    details.append(list, help);
    box.append(details);
  }
}

// The list of matches for one title, with a search for another title. A choice applies to every file of the group.
function chooser(group) {
  const mode = state.view;
  const picked = state.picks[mode][group.key];
  const form = el('form', 'chooser');

  const search = el('div', 'chooser-search');
  const input = el('input');
  input.type = 'text';
  input.value = group.title;
  input.spellcheck = false;
  input.setAttribute('aria-label', t('chooser.title'));
  const find = el('button', 'btn small', t('chooser.search'));
  find.type = 'button';
  search.append(input, find);
  form.append(search);

  const list = el('div', 'chooser-list');
  list.setAttribute('role', 'radiogroup');
  group.choices.forEach((choice, index) => {
    const label = el('label', 'choice');
    const radio = el('input');
    radio.type = 'radio';
    radio.name = 'choice';
    radio.value = String(choice.id);
    radio.checked = group.chosen === null ? index === 0 : choice.id === group.chosen;
    label.append(radio, el('span', '', choiceName(choice)));
    const more = [choice.other, choice.note].filter(Boolean).join(' · ');
    if (more) label.append(el('span', 'dim', more));
    list.append(label);
  });
  if (!group.choices.length) list.append(el('p', 'chooser-none', t('chooser.none')));
  form.append(list);

  const foot = el('div', 'chooser-foot');
  const n = state.items.filter((i) => i.group === group.key).length;
  foot.append(el('span', '', n === 1 ? t('chooser.files_1') : t('chooser.files', { n })));
  if (picked) {
    const reset = el('button', 'btn small quiet', t('chooser.reset'));
    reset.type = 'button';
    reset.addEventListener('click', () => {
      delete state.picks[mode][group.key];
      state.chooser = null;
      refresh();
    });
    foot.append(reset);
  }
  const apply = el('button', 'btn small primary', t('chooser.apply'));
  apply.type = 'submit';
  apply.disabled = !group.choices.length;
  foot.append(apply);
  form.append(foot);

  const searchAgain = () => {
    const query = input.value.trim();
    if (!query) return;
    state.picks[mode][group.key] = { id: null, query };
    state.chooser.focus = true;
    refresh();
  };
  find.addEventListener('click', searchAgain);
  form.addEventListener('submit', (event) => {
    event.preventDefault();
    // Enter in the search field searches; otherwise the marked match is taken.
    if (document.activeElement === input && input.value.trim() !== group.title) return searchAgain();
    const checked = form.querySelector('input[name="choice"]:checked');
    if (!checked) return;
    state.picks[mode][group.key] = { id: Number(checked.value), query: picked?.query || null };
    state.chooser = null;
    refresh();
  });
  return form;
}

function renderRows() {
  const has = state.items.length > 0;
  $('rename-count').textContent = !has ? '' : state.items.length === 1 ? t('rename.count_1') : t('rename.count', { n: state.items.length });
  $('rename-empty').hidden = has;
  $('rename-table').hidden = !has;
  const rows = $('rename-rows');
  rows.replaceChildren();
  let previous = null;
  for (const item of state.items) {
    const tr = el('tr', `row-${item.status}`);
    const oldCell = el('td');
    oldCell.append(el('div', 'name old', baseName(item.source)));
    tr.append(oldCell);

    const newCell = el('td');
    if (item.target && item.status !== 'no_match') {
      newCell.append(markedName(baseName(item.source), shownTarget(item)));
      if (item.status === 'conflict') newCell.append(el('div', 'sub', explain(item.detail)));
      else if (item.status === 'unchanged') newCell.append(el('div', 'sub', t('status.unchanged')));
      else if (hasText(`matched.${item.matched}`)) newCell.append(el('div', 'sub', t(`matched.${item.matched}`)));
    } else if (item.status === 'no_match') {
      newCell.append(el('div', 'reason', explain(item.detail)));
      if (item.matched && !hasText(`matched.${item.matched}`)) newCell.append(el('div', 'sub', item.matched));
    } else {
      newCell.append(el('div', 'name new', '…'));
    }
    const match = matchLine(item, previous);
    if (match) newCell.append(match);
    const episode = episodeLine(item);
    if (episode) newCell.append(episode);
    previous = item;
    tr.append(newCell);

    const xCell = el('td', 'col-x');
    const x = el('button', 'x', '×');
    x.title = t('col.remove');
    x.setAttribute('aria-label', `${t('col.remove')}: ${baseName(item.source)}`);
    x.addEventListener('click', () => {
      state.files[state.view] = state.files[state.view].filter((f) => f !== item.source);
      delete state.episodePicks[item.source];
      refresh();
    });
    xCell.append(x);
    tr.append(xCell);
    rows.append(tr);
  }
  if (state.chooser?.focus) {
    const input = rows.querySelector('.chooser input[type="text"]');
    if (input) {
      input.focus();
      input.select();
    }
  }
  renderMissing();
  renderSummary();
}

function counts() {
  const c = { ok: 0, unchanged: 0, conflict: 0, no_match: 0, unsure: 0 };
  for (const item of state.items) if (item.status in c) c[item.status] += 1;
  return c;
}

function readyCount() {
  const c = counts();
  return c.ok + ($('conflict').value === 'skip' ? 0 : c.conflict);
}

function renderSummary() {
  const c = counts();
  const box = $('summary');
  box.replaceChildren();
  const add = (key, n, cls) => {
    if (!n) return;
    if (box.childNodes.length) box.append(', ');
    const span = el('span', cls);
    const [before, after] = t(key, { n: '\u0000' }).split('\u0000');
    span.append(before, el('b', '', String(n)), after);
    box.append(span);
  };
  add('summary.ready', c.ok);
  add('summary.unchanged', c.unchanged);
  add('summary.unsure', c.unsure, 'warn');
  if (c.unsure) {
    // Takes the best guess for every group that still waits.
    const all = el('button', 'btn small quiet', t('summary.confirm_all'));
    all.type = 'button';
    all.addEventListener('click', () => {
      const picks = state.picks[state.view];
      for (const group of state.groups) {
        if (group.unsure && group.chosen !== null) picks[group.key] = { id: group.chosen, query: picks[group.key]?.query || null };
      }
      state.chooser = null;
      refresh();
    });
    box.append(' ', all);
  }
  add('summary.conflict', c.conflict, 'warn');
  add('summary.nomatch', c.no_match, 'warn');

  const n = readyCount();
  const action = $('action').value;
  $('go').disabled = n === 0 || state.busy;
  $('go').textContent = n === 0 ? t('go.none') : n === 1 ? t(`go.${action}_1`) : t(`go.${action}`, { n });
  $('clear').hidden = !state.items.length;
}

// ---------- Rules ----------

function buildRuleMenu() {
  const menu = $('rule-add');
  menu.replaceChildren();
  const first = el('option', '', t('rules.add'));
  first.value = '';
  menu.append(first);
  for (const type of Object.keys(RULE_DEFAULTS)) {
    const option = el('option', '', t(`rule.${type}`));
    option.value = type;
    menu.append(option);
  }
}

function renderRules() {
  const list = $('rule-list');
  list.replaceChildren();
  document.querySelector('.rules-none')?.remove();
  if (!state.rules.length) {
    $('rules-panel').append(el('p', 'rules-none', t('rules.none')));
    return;
  }
  state.rules.forEach((rule, index) => {
    const li = el('li', 'rule');
    li.append(el('span', 'rule-name', t(`rule.${rule.type}`)));
    const text = (key, label) => {
      const input = el('input');
      input.type = 'text';
      input.value = rule[key];
      input.placeholder = t(label);
      input.setAttribute('aria-label', t(label));
      input.spellcheck = false;
      input.addEventListener('input', () => {
        rule[key] = input.value;
        debounceRefresh();
      });
      li.append(input);
    };
    const number = (key, label, min) => {
      const wrap = el('label', 'check', `${t(label)} `);
      const input = el('input');
      input.type = 'number';
      input.value = rule[key];
      input.min = min;
      input.addEventListener('input', () => {
        rule[key] = Math.max(min, parseInt(input.value, 10) || min);
        debounceRefresh();
      });
      wrap.append(input);
      li.append(wrap);
    };
    const toggle = (key, label) => {
      const wrap = el('label', 'check');
      const input = el('input');
      input.type = 'checkbox';
      input.checked = rule[key];
      input.addEventListener('change', () => {
        rule[key] = input.checked;
        refresh();
      });
      wrap.append(input, ` ${t(label)}`);
      li.append(wrap);
    };
    const choice = (key, options) => {
      const select = el('select');
      for (const value of options) {
        const option = el('option', '', t(`rule.${value}`));
        option.value = value;
        select.append(option);
      }
      select.value = rule[key];
      select.addEventListener('change', () => {
        rule[key] = select.value;
        refresh();
      });
      li.append(select);
    };

    if (rule.type === 'replace') {
      text('find', 'rule.find');
      text('with', 'rule.with');
      toggle('regex', 'rule.regex');
      toggle('case_sensitive', 'rule.case_sensitive');
    } else if (rule.type === 'case') {
      choice('mode', ['lower', 'upper', 'title', 'sentence']);
    } else if (rule.type === 'insert') {
      text('text', 'rule.text');
      choice('position', ['start', 'end']);
    } else if (rule.type === 'remove') {
      number('from', 'rule.from', 0);
      number('count', 'rule.count', 0);
    } else if (rule.type === 'number') {
      number('start', 'rule.first', 0);
      number('step', 'rule.step', 1);
      number('pad', 'rule.pad', 1);
      choice('position', ['start', 'end']);
      text('separator', 'rule.separator');
    }

    const x = el('button', 'x', '×');
    x.type = 'button';
    x.title = t('rules.remove');
    x.setAttribute('aria-label', t('rules.remove'));
    x.addEventListener('click', () => {
      state.rules.splice(index, 1);
      renderRules();
      refresh();
    });
    li.append(x);
    list.append(li);
  });
}

let ruleTimer;
function debounceRefresh() {
  clearTimeout(ruleTimer);
  ruleTimer = setTimeout(refresh, 250);
}

// ---------- Apply ----------

function renderOutput() {
  const button = $('output');
  // The field is labelled as the target folder, so the button names only the place.
  button.textContent = state.output ? baseName(state.output) : t('output.here');
  button.title = state.output ? `${state.output}\n${t('output.reset')}: Shift` : '';
}

async function chooseOutput(event) {
  if (event.shiftKey || (state.output && event.altKey)) {
    state.output = null;
  } else {
    const picked = await dialog.open({ directory: true });
    // Cancelling the dialog while a folder is set returns to "same place".
    state.output = picked || null;
  }
  renderOutput();
  refresh();
}

async function go() {
  if (state.busy) return;
  const action = $('action').value;
  const mode = state.view;
  state.busy = true;
  renderSummary();
  try {
    const report = await invoke('apply', { items: state.items, action, onConflict: $('conflict').value });
    const n = report.done.length;
    if (action === 'move') {
      // The list follows the files to their new names.
      const moved = new Map(report.done.map((c) => [c.from, c.to]));
      state.files[mode] = state.files[mode].map((f) => moved.get(f) || f);
      // A file under its new name carries its episode in the name.
      for (const from of moved.keys()) delete state.episodePicks[from];
    }
    if (report.failed.some((f) => f.reason === 'no_trash')) {
      toast(t('toast.no_trash', { n, f: report.failed.length }), report.history_id, true);
    } else if (report.failed.length || report.skipped.length) {
      toast(t('toast.partial', { n, s: report.skipped.length, f: report.failed.length }), report.history_id, true);
    } else if (action === 'test') {
      toast(t('toast.test', { n }));
    } else if (report.done.some((c) => c.lost)) {
      toast(t('toast.done_lost', { n, r: report.done.filter((c) => c.lost).length }), report.history_id);
    } else {
      const key = action === 'move' ? 'toast.done' : action === 'copy' ? 'toast.done_copy' : 'toast.done_link';
      toast(t(key, { n }), report.history_id);
    }
  } catch (error) {
    fail(error);
  }
  state.busy = false;
  refresh();
}

async function undo(id) {
  try {
    const entry = (await invoke('history_list')).find((e) => e.id === id);
    const report = await invoke('history_undo', { id });
    if (entry && entry.action === 'move') {
      const back = new Map(entry.changes.map((c) => [c.to, c.from]));
      for (const mode of MODES) state.files[mode] = state.files[mode].map((f) => back.get(f) || f);
    }
    if (report.failed.length) toast(t('toast.undo_failed', { n: report.restored, f: report.failed.length }), null, true);
    else if (report.lost && report.lost.length) toast(t('toast.undone_lost', { n: report.restored, r: report.lost.length }), null, true);
    else if (report.in_trash && report.in_trash.length) toast(t('toast.undone_trash', { n: report.restored, r: report.in_trash.length }));
    else toast(t('toast.undone', { n: report.restored }));
  } catch (error) {
    fail(error);
  }
  if (state.view === 'history') renderHistory();
  else refresh();
}

// ---------- Introduction ----------

const welcome = { step: 0, steps: 4 };

function openWelcome() {
  welcome.step = 0;
  $('welcome-ui').value = state.settings.ui_language || document.documentElement.lang || 'en';
  $('welcome-tmdb').value = state.settings.tmdb_key || '';
  $('welcome-acoustid').value = state.settings.acoustid_key || '';
  renderWelcome();
  $('welcome').showModal();
}

function renderWelcome() {
  const { step, steps } = welcome;
  document.querySelectorAll('.welcome-step').forEach((section) => {
    section.hidden = Number(section.dataset.step) !== step;
  });
  document.querySelectorAll('.welcome-steps span').forEach((bar, i) => bar.classList.toggle('on', i <= step));
  $('welcome-count').textContent = t('welcome.count', { n: step + 1, of: steps });
  $('welcome-back').hidden = step === 0;
  $('welcome-next').textContent = t(step === steps - 1 ? 'welcome.done' : 'welcome.next');
  if (step === 3) renderWelcomeTools();
}

async function renderWelcomeTools() {
  const tools = await askTools();
  const status = $('welcome-mkv');
  status.className = `welcome-status ${tools ? 'found' : 'missing'}`;
  status.textContent = tools
    ? t('settings.mkvtoolnix_found', { version: tools[1] || 'MKVToolNix', folder: tools[0] })
    : t('welcome.mkv_missing');
  $('welcome-mkv-get').hidden = !!tools;
  $('welcome-mkv-again').hidden = !!tools;
}

// Finished or skipped: what was entered is kept, and the introduction does not come again.
async function closeWelcome() {
  Object.assign(state.settings, {
    welcomed: true,
    ui_language: $('welcome-ui').value,
    tmdb_key: $('welcome-tmdb').value.trim(),
    acoustid_key: $('welcome-acoustid').value.trim(),
  });
  await saveSettings();
  $('welcome').close();
}

function bindWelcome() {
  $('welcome-ui').addEventListener('change', () => {
    setLanguage($('welcome-ui').value);
    renderWelcome();
  });
  $('welcome-next').addEventListener('click', () => {
    if (welcome.step === welcome.steps - 1) return closeWelcome();
    welcome.step += 1;
    renderWelcome();
  });
  $('welcome-back').addEventListener('click', () => {
    welcome.step = Math.max(0, welcome.step - 1);
    renderWelcome();
  });
  $('welcome-skip').addEventListener('click', closeWelcome);
  // Esc closes it like skipping.
  $('welcome').addEventListener('cancel', (event) => {
    event.preventDefault();
    closeWelcome();
  });
  $('welcome').addEventListener('close', () => {
    nameTray();
    buildRuleMenu();
    show(state.view);
    offerCrashReport();
  });
  $('welcome-mkv-again').addEventListener('click', () => {
    state.tracks.tools = undefined;
    renderWelcomeTools();
  });
  document.querySelectorAll('[data-link]').forEach((button) =>
    button.addEventListener('click', () => invoke('open_link', { name: button.dataset.link }).catch(fail)),
  );
}

// ---------- Problem reports ----------

// Script errors in the window are noted for the next report; the app goes on.
function catchUiErrors() {
  const note = (line) => {
    try {
      invoke?.('ui_error', { line: String(line).slice(0, 500) }).catch(() => {});
    } catch {
      // Without the app there is nowhere to note it.
    }
  };
  window.addEventListener('error', (event) => note(`${event.message} (${baseName(event.filename || '')}:${event.lineno || 0})`));
  window.addEventListener('unhandledrejection', (event) => note(`Unhandled: ${event.reason?.message || event.reason}`));
}

let report = null;

function openReport(title, lead, text, id) {
  report = { id, text, title };
  $('report-title').textContent = title;
  $('report-lead').textContent = lead;
  $('report-text').textContent = text;
  $('report').showModal();
}

async function closeReport() {
  $('report').close();
}

// Renovo crashed last time: offer the report once.
async function offerCrashReport() {
  const pending = await invoke('crash_pending').catch(() => null);
  if (!pending) return;
  openReport(t('report.crash_title'), t('report.crash_lead'), pending.text, pending.id);
}

async function reportProblem() {
  const about = await invoke('crash_about').catch(() => '');
  openReport(t('report.problem_title'), t('report.problem_lead'), about, null);
}

function bindReport() {
  $('report-problem').addEventListener('click', reportProblem);
  $('report-close').addEventListener('click', closeReport);
  $('report-copy').addEventListener('click', async () => {
    try {
      await navigator.clipboard.writeText(report.text);
      toast(t('report.copied'));
    } catch (error) {
      fail(error);
    }
  });
  $('report-send').addEventListener('click', async () => {
    const first = report.text.split('\n').find((line) => line.startsWith('Panic')) || '';
    const title = report.id ? `Crash: ${first.replace(/^Panic in thread '[^']*' at /, '').slice(0, 80)}` : 'Problem: ';
    try {
      await invoke('crash_send', { title, text: report.text });
    } catch (error) {
      fail(error);
    }
  });
  // However it is closed, a crash report is not offered again.
  $('report').addEventListener('close', () => {
    if (report?.id) invoke('crash_seen', { id: report.id }).catch(() => {});
  });
}

// ---------- History ----------

async function renderHistory() {
  const entries = await invoke('history_list');
  $('history-empty').hidden = entries.length > 0;
  const list = $('history-list');
  list.replaceChildren();
  for (const entry of entries) {
    const li = el('li');
    const details = el('details');
    const summary = el('summary');
    summary.append(el('span', 'when', entry.time));
    summary.append(el('span', 'what', `${t(`action.${entry.action}`)}, ${entry.changes.length === 1 ? t('history.files_1') : t('history.files', { n: entry.changes.length })}`));
    if (entry.undone) {
      summary.append(el('span', 'gone', t('history.undone')));
    } else {
      const button = el('button', 'btn small', t('history.undo'));
      button.addEventListener('click', (event) => {
        event.preventDefault();
        undo(entry.id);
      });
      summary.append(button);
    }
    details.append(summary);
    const changes = el('div', 'changes');
    for (const change of entry.changes) {
      const row = el('div', 'change');
      if (entry.action === 'tracks' && change.from === change.to) {
        row.append(el('b', '', baseName(change.to)), `  ${t(change.replaced ? 'history.tracks_new' : 'history.tracks_edit')}`);
      } else {
        row.append(`${baseName(change.from)}  →  `, el('b', '', baseName(change.to)));
      }
      row.title = `${change.from}\n${change.to}`;
      changes.append(row);
    }
    details.append(changes);
    li.append(details);
    list.append(li);
  }
}

// ---------- Checksums ----------

async function computeSums() {
  const { files } = state.sums;
  if (state.sums.verify || !files.length) return renderSums();
  state.sums.rows = files.map((path) => ({ path, hash: '', error: '', pending: true }));
  renderSums();
  try {
    state.sums.rows = await invoke('checksum_compute', { files, algo: $('sum-algo').value });
  } catch (error) {
    fail(error);
  }
  renderSums();
}

function renderSums() {
  const verify = state.sums.verify;
  const rows = verify || state.sums.rows;
  $('sum-empty').hidden = rows.length > 0;
  $('sum-table').hidden = rows.length === 0;
  $('sum-save').disabled = !!verify || state.sums.rows.length === 0;
  $('sum-col').textContent = verify ? t('sums.expected') : $('sum-algo').selectedOptions[0].textContent;
  const body = $('sum-rows');
  body.replaceChildren();
  for (const row of rows) {
    const tr = el('tr');
    const file = el('td');
    file.append(el('div', 'name', baseName(row.path)));
    tr.append(file);
    const value = el('td');
    if (verify) value.append(el('span', `verdict-${row.verdict}`, t(`sums.${row.verdict}`)));
    else if (row.pending) value.append(el('span', 'sub', t('sums.computing')));
    else if (row.error) value.append(el('span', 'verdict-missing', row.error));
    else value.append(el('span', 'hash', row.hash));
    tr.append(value);
    body.append(tr);
  }
}

async function saveSums() {
  const algo = $('sum-algo').value;
  try {
    const first = state.sums.files[0];
    const output = await dialog.save({ defaultPath: `${dirName(first)}/checksums.${algo}` });
    if (!output) return;
    await invoke('checksum_create', { files: state.sums.files, algo, output });
    toast(t('toast.sum_saved', { name: baseName(output) }));
  } catch (error) {
    fail(error);
  }
}

async function verifySums() {
  try {
    const file = await dialog.open({ filters: [{ name: 'SFV, MD5, SHA', extensions: ['sfv', 'md5', 'sha1', 'sha256'] }] });
    if (!file) return;
    const checks = await invoke('checksum_verify', { file });
    state.sums.verify = checks;
    state.sums.files = [];
    state.sums.rows = [];
    renderSums();
    const ok = checks.filter((c) => c.verdict === 'ok').length;
    toast(t('sums.verified', { ok, n: checks.length }), null, ok !== checks.length);
  } catch (error) {
    fail(error);
  }
}

// ---------- Toast ----------

let toastTimer;
// `undoId` offers to take a run back. `extra` offers another action instead:
// { label, run, whole (the whole note is clickable), keep (milliseconds shown) }.
function toast(text, undoId, isError, extra) {
  clearTimeout(toastTimer);
  const box = $('toast');
  box.classList.toggle('error', !!isError);
  $('toast-text').textContent = text;
  const button = $('toast-action');
  const action = extra || (undoId ? { label: t('toast.undo'), run: () => undo(undoId) } : null);
  button.hidden = !action;
  const take = () => {
    clearTimeout(toastTimer);
    box.hidden = true;
    action.run();
  };
  if (action) {
    button.textContent = action.label;
    button.onclick = (event) => {
      event.stopPropagation();
      take();
    };
  }
  box.classList.toggle('clickable', !!action?.whole);
  box.onclick = action?.whole ? take : null;
  box.hidden = false;
  toastTimer = setTimeout(() => (box.hidden = true), action?.keep || (undoId ? 12000 : 6000));
}

function fail(error) {
  toast(t('toast.error', { msg: String(error) }), null, true);
}

start().catch((error) => {
  document.body.append(el('pre', 'note', String(error)));
});
