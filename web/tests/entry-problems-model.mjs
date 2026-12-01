import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import assert from 'node:assert/strict';
const result = await build({
  entryPoints: [fileURLToPath(new URL('../src/entry/entry-problems.ts', import.meta.url))],
  bundle: true,
  write: false,
  format: 'esm',
});
const {
  problemFix,
  rowFixes,
  actsHere,
  fixConfirmation,
  fixSettings,
  stripContent,
  openingPlace,
  panelFix,
  leadsTo,
  entryFixContext,
} = await import(
  'data:text/javascript;base64,' + Buffer.from(result.outputFiles[0].text).toString('base64')
);

// The problem strip shows a button for a way out only when it works from
// the entry page; each button either does the fix or opens where it is made.
const plain = { tracks: false, settings: [] };
const listens = { tracks: true, settings: [] };
const none = {};
const fix = (action, reason = none, context = plain) => problemFix(reason, action, context);

// Accepting is done by the strip itself, for either accept-like way out.
assert.deepEqual(fix('accept_as_is'), { kind: 'accept' });
assert.deepEqual(fix('keep_files_only'), { kind: 'accept' });

// Retry needs to know what to retry; a stopped import retries through the
// import, keeping the job that failed.
assert.equal(fix('retry'), undefined, 'retry with nothing named has no button');
assert.deepEqual(fix('retry', { job_id: 'j1' }), { kind: 'retry', job: 'j1' });
assert.deepEqual(fix('retry', { import_id: 'i1', job_id: 'j1' }), {
  kind: 'retry',
  import: 'i1',
  job: 'j1',
});
assert.deepEqual(fix('retry', { import_id: 'i1' }), {
  kind: 'retry',
  import: 'i1',
  job: undefined,
});

// Discarding names one import; without one there is nothing to discard.
assert.equal(fix('discard_import'), undefined);
assert.deepEqual(fix('discard_import', { import_id: 'i1' }), { kind: 'discard', import: 'i1' });

// Deleting goes through the page menu's dialog, never straight to the server.
assert.deepEqual(fix('delete'), { kind: 'remove' });

// Name, match and cover are on the Identity tab, each at its own section.
assert.deepEqual(fix('choose_match'), {
  kind: 'place',
  tab: 'identity',
  section: 'fix-match',
  fallback: undefined,
});
assert.deepEqual(
  fix('search'),
  { kind: 'place', tab: 'identity', section: 'fix-search', fallback: 'fix-match' },
  'search falls back to the match list where a type has no search',
);
assert.equal(fix('name_it').section, 'fix-name');
assert.equal(fix('use_match_name').section, 'fix-name');
assert.equal(fix('add_cover').section, 'fix-cover');

// Track choices open Edit tracks, but only on an entry with a track list.
assert.equal(fix('edit_tracks'), undefined, 'no track list, no Edit tracks button');
assert.equal(fix('number_discs'), undefined);
assert.deepEqual(fix('edit_tracks', none, listens), { kind: 'tracks' });
assert.deepEqual(fix('number_discs', none, listens), { kind: 'tracks' });

// Files tab places.
assert.deepEqual(fix('extra_formats'), {
  kind: 'place',
  tab: 'files',
  section: 'entry-extra-formats',
});
assert.deepEqual(
  fix('check_again'),
  { kind: 'place', tab: 'files', section: 'entry-imports' },
  'AccurateRip is checked again from each import',
);
assert.deepEqual(
  fix('verify_files'),
  { kind: 'verify' },
  'the files are checked again by the strip itself',
);

// An import's own page in Activity, when the reason names the import.
assert.deepEqual(fix('open_import', { import_id: 'i1' }), { kind: 'work', work: 'import:i1' });
assert.deepEqual(
  fix('open_import'),
  { kind: 'place', tab: 'files', section: 'entry-imports' },
  "without an import, the entry's imports",
);
assert.deepEqual(fix('resume_upload', { import_id: 'i1' }), { kind: 'work', work: 'import:i1' });
assert.equal(fix('resume_upload'), undefined, 'resuming needs the import');
assert.deepEqual(fix('choose_main_file', { import_id: 'i1' }), { kind: 'work', work: 'import:i1' });
assert.equal(fix('choose_main_file'), undefined);

// Grouping with other entries is decided on the Identity tab.
assert.deepEqual(fix('group_album'), {
  kind: 'place',
  tab: 'identity',
  section: 'fix-group',
  fallback: undefined,
});
assert.deepEqual(fix('keep_separate'), {
  kind: 'place',
  tab: 'identity',
  section: 'fix-group',
  fallback: undefined,
});

// A type's own way out opens the Settings section that names it, only for
// someone allowed to use that section.
const catalogs = (allowed) => ({
  tracks: false,
  settings: [{ section: 'games/catalogs', fixes: ['game_catalogs'], allowed }],
});
assert.deepEqual(fix('game_catalogs', none, catalogs(true)), {
  kind: 'settings',
  section: 'games/catalogs',
});
assert.equal(
  fix('game_catalogs', none, catalogs(false)),
  undefined,
  'no button for a section the person cannot open',
);
assert.equal(fix('game_catalogs'), undefined, 'no section offers it, no button');
assert.equal(fix('something_new'), undefined, 'an unknown way out gets no button');

// Fixes done in one step are the same for the strip and for Review rows.
assert.ok(['accept_as_is', 'verify_files'].every((action) => actsHere(fix(action))));
assert.ok(
  actsHere(fix('retry', { job_id: 'j1' })) && actsHere(fix('discard_import', { import_id: 'i1' })),
);
assert.ok(!actsHere(fix('delete')) && !actsHere(fix('choose_match')));

// Only discarding asks first; deleting has its own dialog.
assert.ok(fixConfirmation(fix('discard_import', { import_id: 'i1' }), true));
assert.ok(fixConfirmation(fix('discard_import', { import_id: 'i1' }), false));
assert.notEqual(
  fixConfirmation(fix('discard_import', { import_id: 'i1' }), true),
  fixConfirmation(fix('discard_import', { import_id: 'i1' }), false),
  'an import with no entry is not told the entry stays',
);
for (const action of ['accept_as_is', 'delete', 'verify_files'])
  assert.equal(fixConfirmation(fix(action), true), undefined);

// A type's settings sections, allowed by the role each needs.
const type = {
  key: 'games',
  components: {
    settings: [
      { id: 'catalogs', requires: 'administer', fixes: ['game_catalogs'] },
      { id: 'other', requires: 'curate' },
    ],
  },
};
assert.deepEqual(
  fixSettings(type, (requires) => requires === 'curate'),
  [
    { section: 'games/catalogs', fixes: ['game_catalogs'], allowed: false },
    { section: 'games/other', fixes: [], allowed: true },
  ],
);
assert.deepEqual(
  fixSettings({ key: 'other', components: {} }, () => true),
  [],
);

// Review rows: buttons for the first reason only, and only for fixes done in
// one step. Places on the entry get no button; opening the row reaches them.
const way = (action, label = action) => ({ action, label });
const reason = (ways, facts = {}) => ({
  code: 'r',
  label: 'R',
  ...facts,
  ways_out: ways.map((value) => way(value)),
});
const kinds = (reasons, context = plain, entry = true) =>
  rowFixes(reasons, context, entry).map((value) => [value.action, value.fix.kind]);
assert.deepEqual(
  kinds([reason(['choose_match', 'search', 'accept_as_is'])]),
  [['accept_as_is', 'accept']],
  'only Accept as is acts from the row',
);
assert.deepEqual(kinds([reason(['choose_match', 'name_it'])]), [], 'no one-step fix, no button');
assert.deepEqual(
  kinds([reason(['add_cover'])]),
  [['add_cover', 'cover']],
  'Add a cover opens the file picker',
);
assert.deepEqual(
  kinds([reason(['retry', 'discard_import', 'delete'], { import_id: 'i1', job_id: 'j1' })]),
  [
    ['retry', 'retry'],
    ['discard_import', 'discard'],
    ['delete', 'remove'],
  ],
);
assert.deepEqual(kinds([reason(['retry'])]), [], 'a retry naming nothing has no button');
assert.deepEqual(kinds([reason(['verify_files'])]), [['verify_files', 'verify']]);
assert.deepEqual(
  kinds([reason(['resume_upload'], { import_id: 'i1' })]),
  [['resume_upload', 'work']],
  "the import's own page",
);
assert.deepEqual(
  kinds(
    [
      reason([
        'edit_tracks',
        'number_discs',
        'extra_formats',
        'check_again',
        'group_album',
        'keep_separate',
      ]),
    ],
    listens,
  ),
  [],
  'places on the entry',
);
assert.deepEqual(kinds([reason(['game_catalogs'])], catalogs(true)), [
  ['game_catalogs', 'settings'],
]);
assert.deepEqual(kinds([reason(['game_catalogs'])], catalogs(false)), []);
assert.deepEqual(
  kinds([reason(['choose_match']), reason(['accept_as_is'])]),
  [],
  'later reasons do not lend the row their buttons',
);
assert.deepEqual(kinds([]), []);
// An import that never became an entry: only what acts on the import.
assert.deepEqual(
  kinds(
    [reason(['retry', 'discard_import', 'resume_upload', 'keep_files_only'], { import_id: 'i1' })],
    plain,
    false,
  ),
  [
    ['retry', 'retry'],
    ['discard_import', 'discard'],
  ],
);
assert.deepEqual(
  kinds([reason(['retry'], { job_id: 'j1' })], plain, false),
  [],
  'a job retry needs an entry',
);
assert.equal(
  rowFixes([reason(['accept_as_is'])], plain, true)[0].reason.code,
  'r',
  'each button keeps the reason it fixes',
);

// Opening an entry from a Review row lands where its first reason is fixed:
// the first way out that is a place on the page. Reasons fixed in one step
// (from the strip) land on Overview.
assert.deepEqual(openingPlace([reason(['accept_as_is', 'choose_match', 'search'])], plain), {
  tab: 'identity',
  section: 'fix-match',
  fallback: undefined,
});
assert.deepEqual(openingPlace([reason(['search'])], plain), {
  tab: 'identity',
  section: 'fix-search',
  fallback: 'fix-match',
});
assert.deepEqual(openingPlace([reason(['group_album', 'keep_separate'])], plain), {
  tab: 'identity',
  section: 'fix-group',
  fallback: undefined,
});
assert.deepEqual(openingPlace([reason(['extra_formats'])], plain), {
  tab: 'files',
  section: 'entry-extra-formats',
  fallback: undefined,
});
assert.deepEqual(
  openingPlace([reason(['retry', 'discard_import'], { import_id: 'i1' })], plain),
  { tab: 'overview' },
  'one-step fixes are on the strip',
);
assert.deepEqual(
  openingPlace([reason(['number_discs'])], listens),
  { tab: 'overview' },
  'Edit tracks is on Overview',
);
assert.deepEqual(
  openingPlace([reason(['accept_as_is']), reason(['choose_match'])], plain),
  { tab: 'overview' },
  'only the first reason decides',
);
assert.deepEqual(openingPlace([], plain), { tab: 'overview' });

// Review's fix panel holds the Identity parts and import history, so a
// place on Identity is a section of the panel; tracks and every other tab
// open the entry page at that place, and the button says it leaves. Fixes
// done in place, and the ways to Settings and Activity, act as on the strip.
const panel = (action, reason = none, context = listens) =>
  panelFix(problemFix(reason, action, context));
for (const [action, section, fallback] of [
  ['choose_match', 'fix-match'],
  ['search', 'fix-search', 'fix-match'],
  ['name_it', 'fix-name'],
  ['use_match_name', 'fix-name'],
  ['add_cover', 'fix-cover'],
  ['group_album', 'fix-group'],
  ['keep_separate', 'fix-group'],
]) {
  assert.deepEqual(
    panel(action),
    { kind: 'section', section, fallback },
    `${action} is fixed in the panel`,
  );
  assert.equal(leadsTo(panel(action)), undefined, `${action} does not leave Review`);
}
assert.deepEqual(
  panel('edit_tracks'),
  { kind: 'entry', place: { tab: 'overview', tracks: true } },
  'Edit tracks opens the entry page with track editing on',
);
assert.deepEqual(panel('number_discs'), {
  kind: 'entry',
  place: { tab: 'overview', tracks: true },
});
assert.deepEqual(panel('extra_formats'), {
  kind: 'entry',
  place: { tab: 'files', section: 'entry-extra-formats', fallback: undefined },
});
assert.deepEqual(panel('check_again'), {
  kind: 'entry',
  place: { tab: 'files', section: 'entry-imports', fallback: undefined },
});
assert.deepEqual(
  panel('open_import'),
  { kind: 'entry', place: { tab: 'files', section: 'entry-imports', fallback: undefined } },
  "an entry's imports without a named import",
);
for (const action of ['edit_tracks', 'extra_formats', 'check_again'])
  assert.equal(leadsTo(panel(action)), 'entry', `${action} says it opens the entry page`);
assert.deepEqual(panel('open_import', { import_id: 'i1' }), { kind: 'work', work: 'import:i1' });
assert.equal(leadsTo(panel('open_import', { import_id: 'i1' })), 'activity');
assert.deepEqual(panel('game_catalogs', none, catalogs(true)), {
  kind: 'settings',
  section: 'games/catalogs',
});
assert.equal(leadsTo(panel('game_catalogs', none, catalogs(true))), 'settings');
for (const [action, reason] of [
  ['accept_as_is', none],
  ['verify_files', none],
  ['retry', { job_id: 'j1' }],
  ['discard_import', { import_id: 'i1' }],
  ['delete', none],
]) {
  const value = panel(action, reason);
  assert.deepEqual(value, problemFix(reason, action, listens), `${action} acts as on the strip`);
  assert.equal(leadsTo(value), undefined);
}

// The strip's context for one entry: Edit tracks only with a track list on
// an entry that is not removed; Settings sections by the role each needs.
const settingsType = {
  key: 't',
  components: {
    settings: [
      { id: 'a', requires: 'administer' },
      { id: 'm', requires: 'manage' },
      { id: 'c', requires: 'curate' },
    ],
  },
};
const entryOf = (listening, deleted, manage, curate) => ({
  supports_listening: listening,
  deleted,
  effective_permissions: { can_manage_access: manage, can_curate: curate },
});
assert.equal(entryFixContext(entryOf(true, false, false, true), settingsType, false).tracks, true);
assert.equal(
  entryFixContext(entryOf(true, true, false, true), settingsType, false).tracks,
  false,
  'a removed entry has no track editing',
);
assert.equal(
  entryFixContext(entryOf(false, false, false, true), settingsType, false).tracks,
  false,
);
assert.deepEqual(
  entryFixContext(entryOf(false, false, true, false), settingsType, true).settings.map(
    (value) => value.allowed,
  ),
  [true, true, false],
);
assert.deepEqual(
  entryFixContext(entryOf(false, false, false, true), settingsType, false).settings.map(
    (value) => value.allowed,
  ),
  [false, false, true],
);

// The strip says an album's playback problem exactly once, as the server
// decides: by a reason with its ways out, or by the server's note when no
// reason says it (tracks that can't play, or none read with no import left).
// It reads again only while the server says the reasons aren't known yet.
const playbackReason = { code: 'album_playback', sentence: 'Choose what plays.', ways_out: [] };
assert.deepEqual(stripContent(undefined), { reasons: [], note: undefined, rereadAfter: undefined });
assert.deepEqual(
  stripContent({
    review_reasons: [playbackReason],
    album_playback_note: null,
    track_reasons_pending: false,
  }),
  { reasons: [playbackReason], note: undefined, rereadAfter: undefined },
  'a reason says it: no note, no reading again',
);
assert.deepEqual(
  stripContent({
    review_reasons: [],
    album_playback_note: "Some tracks can't play.",
    track_reasons_pending: false,
  }),
  { reasons: [], note: "Some tracks can't play.", rereadAfter: undefined },
  'no reason says it: the note, once',
);
// A stopped import: its own reason is the only thing said.
const stopped = { code: 'import_failed', sentence: 'The import stopped.', ways_out: [] };
assert.deepEqual(
  stripContent({ review_reasons: [stopped], track_reasons_pending: false }).note,
  undefined,
);
const pending = stripContent({
  review_reasons: [],
  album_playback_note: 'Not read yet.',
  track_reasons_pending: true,
});
assert.equal(pending.note, 'Not read yet.');
assert.ok(pending.rereadAfter > 0, 'reads again while the reasons are not known');
console.log(
  'Problem strip buttons do their fix or open its place, and only when one exists; Review rows offer the one-step ones; album playback is said once.',
);
