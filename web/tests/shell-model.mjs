// Model tests for the navigation shell: reading addresses (including
// malformed ones), where a page sits in the sidebar, what asks before work
// is lost, the running-work line, and which Settings sections each role gets.
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import assert from 'node:assert/strict';
const source = fileURLToPath(new URL('../src/', import.meta.url));
const result = await build({
  stdin: {
    contents: `
 export * from './shell/browse-navigation';
 export {runningLabel,progressingImports} from './shell/running-work';
 export {startUpload,updateUpload,finishUpload,failUpload,dismissUpload,runningUploads,uploadsRunning} from './shared/uploads';
 export {allowed} from './settings/settings-sections';
 export {collectionSections} from './settings/settings-collection';
 export {serverSections} from './settings/settings-server';
 export {collectionsSection,collectionsSectionShown} from './settings/settings-collections';
 export {sameName,deletionLosses} from './settings/settings-collections-page';
 export {headerPlayback} from './player/album-playback';
 import './settings/type-settings-parts';
`,
    resolveDir: source,
    loader: 'ts',
  },
  bundle: true,
  write: false,
  format: 'esm',
  platform: 'neutral',
  mainFields: ['module', 'main'],
  define: { 'process.env.NODE_ENV': '"production"' },
  alias: { '@collector/runtime': source + 'shared/runtime.ts' },
});
// A minimal browser: the address, and a page with or without a draft.
let address = new URL('http://host.example/');
let draft = false;
let confirmed = false;
const asked = [];
globalThis.location = {
  get pathname() {
    return address.pathname;
  },
  get search() {
    return address.search;
  },
  get href() {
    return address.href;
  },
};
globalThis.document = { querySelector: () => (draft ? {} : null) };
globalThis.window = {
  confirm: (message) => {
    asked.push(message);
    return confirmed;
  },
};
const shell = await import(
  'data:text/javascript;base64,' + Buffer.from(result.outputFiles[0].text).toString('base64')
);
const at = (href) => {
  address = new URL(href, 'http://host.example');
  return shell.readLocation();
};

// Malformed escapes do not stop the app; they name nothing.
for (const href of ['/entry/%E0%A4%A', '/entry/%', '/settings/%ZZ', '/entry/abc/%E0%A4%A']) {
  assert.doesNotThrow(() => at(href), `${href} must not throw`);
}
assert.equal(at('/entry/%E0%A4%A').page, 'entry');
assert.equal(
  at('/entry/%E0%A4%A').item,
  '%E0%A4%A',
  'a malformed id is kept as written, so it matches no entry',
);
assert.equal(
  at('/settings/%ZZ').section,
  '%ZZ',
  'a malformed section matches no section and is corrected',
);
assert.equal(at('/entry/a%2Fb').item, 'a/b', 'a well-formed escape is decoded');

// Trailing slashes and extra segments.
assert.equal(at('/review/').page, 'metadata');
assert.equal(at('/activity/').page, 'activity');
assert.equal(shell.canonicalPath(at('/review/')), '/review');
assert.equal(shell.canonicalPath(at('/entry/abc/files/extra')), '/entry/abc/files');
assert.equal(shell.canonicalPath(at('/entry/abc/')), '/entry/abc');
assert.equal(
  shell.canonicalPath(at('/settings/music/import-defaults/')),
  '/settings/music/import-defaults',
);
assert.equal(shell.canonicalPath(at('/pair')), '/pair', 'pages outside the router keep their path');
assert.equal(
  shell.canonicalPath(at('/entry/%E0%A4%A')),
  '/entry/%E0%A4%A',
  'a malformed address is kept as typed, not escaped again',
);
for (const href of ['/entry', '/entry/']) {
  assert.equal(at(href).page, 'library', `${href} opens the Library`);
  assert.equal(shell.canonicalPath(at(href)), '/');
}

// Addresses round-trip.
for (const href of [
  '/entry/abc/files?from=review',
  '/entry/abc?from=review&queue=l%3Dneeds%26n%3D3%26k%3D00ff',
  '/settings/people?collection=c1',
  '/review?collection=c1',
  '/?collection=c1&search=blue&sort=artist',
]) {
  const route = at(href);
  assert.equal(shell.browseUrl(route), href, `${href} round-trips`);
}
assert.equal(at('/?sort=nonsense&filter=nonsense').sort, 'title', 'an unknown sort falls back');
assert.equal(
  at('/review?queue=l%3Dneeds%26n%3D1').queue,
  '',
  'only an entry page is a step of a Review queue',
);
assert.equal(at('/?filter=nonsense').filter, 'all', 'an unknown filter falls back');

// Sidebar place.
assert.equal(
  shell.placeOf({ page: 'entry', from: 'review' }),
  'metadata',
  'an entry opened from Review stays under Review',
);
assert.equal(shell.placeOf({ page: 'entry', from: '' }), 'library');
assert.equal(shell.placeOf({ page: 'activity', from: '' }), 'settings');

// What asks before work is lost. Uploads keep running across pages, so moving
// between pages asks only about page drafts; closing the tab and signing out
// ask about uploads too.
address = new URL('http://host.example/');
assert.equal(shell.unsavedWorkConfirmed(), true);
assert.equal(shell.workWouldBeLost(), false);
assert.equal(asked.length, 0, 'nothing to lose asks nothing');
draft = true;
confirmed = false;
assert.equal(shell.unsavedWorkConfirmed(), false, 'declining keeps the draft');
assert.equal(asked.length, 1);
assert.equal(shell.workWouldBeLost(), true, 'a draft makes closing the tab ask');
draft = false;
asked.length = 0;
shell.startUpload('u1', 'Blue Album', 'import-1');
shell.updateUpload('u1', 5, 10);
assert.deepEqual(
  shell.runningUploads().map((value) => [value.label, value.sent, value.total]),
  [['Blue Album', 5, 10]],
);
assert.equal(
  shell.unsavedWorkConfirmed(),
  true,
  'moving to another page does not stop an upload, so it does not ask',
);
assert.equal(shell.workWouldBeLost(), true, 'closing the tab during an upload asks');
assert.equal(
  shell.signOutConfirmed(),
  false,
  'signing out during an upload asks, and declining stays signed in',
);
assert.equal(asked.length, 1);
confirmed = true;
assert.equal(shell.signOutConfirmed(), true);
shell.finishUpload('u1');
assert.equal(shell.uploadsRunning(), false);
assert.equal(shell.workWouldBeLost(), false);
// A failed upload stays listed with its reason and the import it belongs to,
// but nothing is left to lose by closing the tab.
shell.startUpload('u2', '5 files', 'import-2');
shell.failUpload('u2', 'The server went away.');
assert.deepEqual(
  shell.runningUploads().map((value) => [value.failed, value.importId]),
  [['The server went away.', 'import-2']],
);
assert.equal(shell.uploadsRunning(), false);
assert.equal(shell.workWouldBeLost(), false);
shell.startUpload('u2', '5 files', 'import-2');
assert.equal(shell.runningUploads()[0].failed, undefined, 'resuming clears the failure');
shell.failUpload('u2', 'Again.');
shell.dismissUpload('u2');
assert.deepEqual(shell.runningUploads(), [], 'dismissing removes it');

// The running-work line counts imports and names each kind of batch.
assert.equal(
  shell.runningLabel({ imports: 2, more: false, batches: {} }),
  'You have 2 imports running',
);
assert.equal(
  shell.runningLabel({ imports: 1, more: false, batches: {} }),
  'You have 1 import running',
);
assert.equal(
  shell.runningLabel({ imports: 50, more: true, batches: {} }),
  'You have 50+ imports running',
);
const both = shell.runningLabel({
  imports: 1,
  more: false,
  batches: { music_preparation: 1, accurate_rip: 2 },
});
assert.ok(
  both.includes('import running') && both.split(' · ').length === 3,
  'each batch kind is named separately',
);
assert.notEqual(
  shell.runningLabel({ imports: 0, more: false, batches: { music_preparation: 1 } }),
  shell.runningLabel({ imports: 0, more: false, batches: { metadata: 1 } }),
  'batch kinds are told apart',
);

// Only imports the server is working on count as running.
const ingest = (phase, work = []) => ({ phase, work });
assert.equal(
  shell.progressingImports([
    ingest('processing', [{ state: 'running' }]),
    ingest('staging'),
    ingest('awaiting_review', [{ state: 'queued' }]),
    ingest('staging', [{ state: 'queued' }]),
  ]),
  2,
  'stalled uploads and imports awaiting a decision are not running',
);

// Settings sections by role. Import defaults needs the owner's role, as its
// server route does.
const collection = (can_curate, can_manage_access) => ({
  id: 'c1',
  name: 'Music',
  binding: { state: 'assigned', module: 'org.junk.music' },
  supports_listening: true,
  effective_permissions: { can_curate, can_manage_access },
});
const visible = (value, curation = true, canAdminister = false) =>
  shell
    .collectionSections(value)
    .filter((section) => shell.allowed(section, { curation, canAdminister, collection: value }))
    .map((section) => section.id);
const owner = visible(collection(true, true));
assert.ok(
  owner.includes('music/import-defaults') && owner.includes('people'),
  'an owner sees Import defaults and People',
);
const curator = visible(collection(true, false));
assert.ok(!curator.includes('music/import-defaults'), 'a curator is not offered Import defaults');
assert.ok(!curator.includes('people'), 'a curator is not offered People');
assert.ok(
  curator.includes('email') && curator.includes('storage'),
  'a curator gets the curating sections',
);
assert.deepEqual(visible(collection(false, false)), [], 'a viewer gets no collection sections');
assert.deepEqual(
  visible(collection(true, true), false),
  [],
  'without curation at this address, nothing in the collection group',
);
const games = {
  ...collection(true, true),
  binding: { state: 'assigned', module: 'org.junk.games' },
};
assert.ok(!visible(games).includes('games/catalogs'), 'game catalogs need a server administrator');
assert.ok(visible(games, true, true).includes('games/catalogs'));
assert.ok(
  shell.serverSections
    .filter((section) => section !== shell.collectionsSection)
    .every(
      (section) =>
        !shell.allowed(section, {
          curation: true,
          canAdminister: false,
          collection: collection(true, true),
        }),
    ),
  'server sections other than Collections need a server administrator',
);
// Server → Collections: administrators, and Owners where collections can be
// changed; nobody else.
assert.ok(shell.serverSections.includes(shell.collectionsSection));
assert.equal(
  shell.collectionsSectionShown({ canAdminister: true, curation: true, manageAnywhere: false }),
  true,
  'an administrator gets Collections',
);
assert.equal(
  shell.collectionsSectionShown({ canAdminister: false, curation: true, manageAnywhere: true }),
  true,
  'an Owner who is not an administrator gets Collections',
);
assert.equal(
  shell.collectionsSectionShown({ canAdminister: false, curation: true, manageAnywhere: false }),
  false,
  'a curator or viewer who owns nothing does not',
);
assert.equal(
  shell.collectionsSectionShown({ canAdminister: false, curation: false, manageAnywhere: true }),
  false,
  'not at an address where collections cannot be changed',
);
// An Owner who deletes their last collection keeps the section: while it is
// open, and while anything of theirs is still being deleted.
assert.equal(
  shell.collectionsSectionShown({
    canAdminister: false,
    curation: true,
    manageAnywhere: false,
    open: true,
  }),
  true,
  'the open section stays after deleting the last owned collection',
);
assert.equal(
  shell.collectionsSectionShown({
    canAdminister: false,
    curation: true,
    manageAnywhere: false,
    removing: true,
  }),
  true,
  'a former Owner reaches Being deleted',
);
assert.equal(
  shell.collectionsSectionShown({
    canAdminister: false,
    curation: false,
    manageAnywhere: false,
    removing: true,
    open: true,
  }),
  false,
  'never where collections cannot be changed',
);
// The delete confirmation: the typed name must be the collection's name;
// letter case matters, surrounding spaces, accent encoding and invisible
// characters do not.
assert.ok(shell.sameName('Music', 'Music'));
assert.ok(shell.sameName('  Music ', 'Music'));
assert.ok(!shell.sameName('music', 'Music'), 'letter case matters');
assert.ok(!shell.sameName('Musi', 'Music'), 'a prefix is not the name');
assert.ok(!shell.sameName('', '') && !shell.sameName('\u200b', ''), 'nothing typed never confirms');
assert.ok(!shell.sameName('Music', 'Mu\u00ADsic'), 'a soft hyphen counts, as on the server');
assert.ok(shell.sameName('Cafe\u0301', 'Café'), 'accent encoding does not matter');
assert.ok(
  shell.sameName('Mu\u200bsic\u202e', 'Music'),
  'zero-width and direction characters are ignored',
);
// What deleting removes: every kind with something in it, and always the
// entries, so an empty collection says it has none.
const preview = (extra = {}) => ({
  entry_count: 0,
  removed_entry_count: 0,
  import_count: 0,
  extra_format_count: 0,
  attachment_count: 0,
  list_count: 0,
  member_count: 0,
  ...extra,
});
assert.equal(
  shell.deletionLosses(preview()).length,
  1,
  'an empty collection lists only its zero entries',
);
assert.match(shell.deletionLosses(preview())[0], /^0 entries/);
const full = shell.deletionLosses(
  preview({
    entry_count: 1,
    removed_entry_count: 2,
    import_count: 3,
    extra_format_count: 4,
    attachment_count: 5,
    list_count: 6,
    member_count: 7,
  }),
);
assert.equal(full.length, 7, 'every kind that has something is listed');
for (const [index, number] of [1, 2, 3, 4, 5, 6, 7].entries())
  assert.ok(full[index].includes(String(number)), `line ${index} carries its count`);
assert.match(full[0], /^1 entry /, 'one entry is singular');
// Header Play and Add to queue.
const album = (extra = {}) => ({
  deleted: false,
  supports_listening: true,
  album_playback: { status: 'ready' },
  ...extra,
});
assert.deepEqual(
  shell.headerPlayback(album(), 0),
  { show: false },
  'nothing playable shows no Play',
);
assert.deepEqual(
  shell.headerPlayback(album(), undefined),
  { show: false },
  'no Play while the count is unknown',
);
assert.deepEqual(
  shell.headerPlayback(album({ supports_listening: false }), 12),
  { show: false },
  'an entry without audio (a game without a soundtrack) shows no Play',
);
assert.deepEqual(
  shell.headerPlayback(album({ deleted: true }), 12),
  { show: false },
  'a removed entry shows no Play',
);
assert.deepEqual(shell.headerPlayback(album(), 12), { show: true });
const refused = shell.headerPlayback(
  album({ album_playback: { status: 'needs_attention', reason: 'Disc 2 is missing.' } }),
  12,
);
assert.ok(
  refused.show && refused.refusal?.startsWith('Disc 2 is missing.'),
  'an album that cannot play whole is refused with the server sentence',
);
console.log('Shell addresses, prompts, running work and Settings roles behave.');
