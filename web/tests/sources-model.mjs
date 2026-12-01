// Model tests for the sources on the Add page: which source shows, reading a
// drop of folders or files (every file found, each with the same path the
// folder picker gives, nothing guessed when the drop is mixed), and the
// purchase details a receipt fills in.
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import assert from 'node:assert/strict';
const source = fileURLToPath(new URL('../src/', import.meta.url));
const result = await build({
  stdin: {
    contents: `export * from './imports/add-sources-model';`,
    resolveDir: source,
    loader: 'ts',
  },
  bundle: true,
  write: false,
  format: 'esm',
  platform: 'neutral',
  alias: { '@collector/runtime': source + 'shared/runtime.ts' },
});
const model = await import(
  'data:text/javascript;base64,' + Buffer.from(result.outputFiles[0].text).toString('base64')
);

// Stand-ins for the browser's dropped entries. A folder's reader hands out
// its contents `batch` at a time, as Chrome does (100 at a time).
const file = (fullPath, bytes = 3) => ({
  isFile: true,
  isDirectory: false,
  fullPath,
  file: (done) => done(new File(['x'.repeat(bytes)], fullPath.split('/').pop())),
});
const folder = (fullPath, children, batch = 2) => ({
  isFile: false,
  isDirectory: true,
  fullPath,
  createReader() {
    let at = 0;
    return {
      readEntries(done) {
        const next = children.slice(at, at + batch);
        at += batch;
        done(next);
      },
    };
  },
});
const broken = (fullPath) => ({
  isFile: true,
  isDirectory: false,
  fullPath,
  file: (_, fail) => fail(new Error('The file could not be read.')),
});
const paths = (found) => found.files.map((f) => f.webkitRelativePath || f.name);

// Which source shows.
assert.equal(model.sourceChoice('receipts', 'browser'), 'receipts');
assert.equal(model.sourceChoice('server', 'browser'), 'server');
assert.equal(
  model.sourceChoice('', 'inbox'),
  'server',
  'a saved server-folder check reopens on Server folder',
);
assert.equal(model.sourceChoice('', 'browser'), 'computer');
assert.equal(
  model.sourceChoice('nonsense', 'browser'),
  'computer',
  'an unknown choice in the address falls back',
);
assert.equal(
  model.sourceChoice('receipts', 'browser', true),
  'computer',
  'adding files to an entry offers only file sources',
);
assert.equal(model.sourceChoice('record', 'inbox', true), 'server');
assert.equal(model.sourceChoice('server', 'browser', true), 'server');

// A dropped folder is walked to the bottom, past more than one batch, and
// every file keeps its path from the dropped folder down.
{
  const albums = folder('/Music', [
    folder('/Music/Album A', [
      file('/Music/Album A/01.flac'),
      file('/Music/Album A/02.flac'),
      file('/Music/Album A/03.flac'),
    ]),
    folder('/Music/Album B', [folder('/Music/Album B/CD1', [file('/Music/Album B/CD1/01.flac')])]),
    file('/Music/notes.txt'),
    folder('/Music/Empty', []),
  ]);
  const found = await model.readDrop([albums]);
  assert.equal(found.folder, true);
  assert.deepEqual(paths(found).sort(), [
    'Music/Album A/01.flac',
    'Music/Album A/02.flac',
    'Music/Album A/03.flac',
    'Music/Album B/CD1/01.flac',
    'Music/notes.txt',
  ]);
  assert.equal(found.files[0].size, 3, 'a dropped file keeps its contents');
}
// Several dropped folders are one drop, each its own root.
{
  const found = await model.readDrop([
    folder('/A', [file('/A/1.flac')]),
    folder('/B', [file('/B/1.flac')]),
  ]);
  assert.equal(found.folder, true);
  assert.deepEqual(paths(found), ['A/1.flac', 'B/1.flac']);
}
// Two dropped folders with one name would merge, so the drop is refused and
// names the folder; case is ignored.
{
  const twice = await model.readDrop([
    folder('/Disc 1', [file('/Disc 1/01 Harbour.flac')]),
    folder('/disc 1', [file('/disc 1/01 Night.flac')]),
  ]);
  assert.match(twice.error, /both called “disc 1”/);
  assert.match(twice.error, /one at a time/);
  assert.equal(
    (
      await model.readDrop([
        folder('/Disc 1', [file('/Disc 1/a')]),
        folder('/Disc 2', [file('/Disc 2/a')]),
      ])
    ).files.length,
    2,
  );
  // Two loose files with one name are refused too, and not called folders.
  const files = await model.readDrop([file('/a/cover.jpg'), file('/b/cover.jpg')]);
  assert.match(files.error, /cover\.jpg/);
  assert.doesNotMatch(files.error, /folder/);
}
// Loose files are one folder's files, as with Choose files, and get no path.
{
  const found = await model.readDrop([file('/01.flac'), file('/cover.png')]);
  assert.equal(found.folder, false);
  assert.deepEqual(
    found.files.map((f) => f.webkitRelativePath ?? ''),
    ['', ''],
  );
  assert.deepEqual(
    found.files.map((f) => f.name),
    ['01.flac', 'cover.png'],
  );
}
// Refusals: a mixed drop, nothing, empty folders, an unreadable entry, too many files.
{
  const mixed = await model.readDrop([folder('/A', [file('/A/1.flac')]), file('/loose.flac')]);
  assert.match(mixed.error, /not both/);
  assert.ok((await model.readDrop([])).error);
  assert.match((await model.readDrop([folder('/Empty', [])])).error, /no files/);
  assert.match((await model.readDrop([null])).error, /Choose folders or Choose files/);
  assert.match(
    (await model.readDrop([folder('/A', [file('/A/1')]), null], undefined, [new File(['x'], '1')]))
      .error,
    /Choose folders or Choose files/,
    'a partly unreadable drop is refused',
  );
  const plain = await model.readDrop([null, null], undefined, [
    new File(['x'], 'a.flac'),
    new File(['y'], 'b.flac'),
  ]);
  assert.equal(plain.folder, false);
  assert.deepEqual(
    plain.files.map((f) => f.name),
    ['a.flac', 'b.flac'],
    'with no entries at all, the dropped files are loose files',
  );
  assert.match(
    (await model.readDrop([folder('/Big', [file('/Big/1'), file('/Big/2'), file('/Big/3')])], 2))
      .error,
    /Too many files/,
  );
  assert.equal(
    (await model.readDrop([folder('/Ok', [file('/Ok/1'), file('/Ok/2')])], 2)).files.length,
    2,
    'the limit itself is allowed',
  );
  await assert.rejects(model.readDrop([folder('/A', [broken('/A/1.flac')])]), /could not be read/);
}

// A download's receipt fills in store, day and order reference; a receipt for
// something physical fills in nothing.
{
  const midday = new Date(2026, 2, 4, 12, 0, 0).toISOString();
  assert.deepEqual(
    model.receiptPurchase(
      { format: 'digital', status: 'purchased', order_reference: ' 1234 ', observed_at: midday },
      'Steam',
    ),
    { store: 'Steam', date: '2026-03-04', order_reference: '1234', source_url: null, cost: null },
  );
  assert.deepEqual(
    model.receiptPurchase(
      { format: 'digital', status: 'purchased', order_reference: '', observed_at: 'not a date' },
      '',
    ),
    { store: null, date: null, order_reference: null, source_url: null, cost: null },
  );
  assert.equal(
    model.receiptPurchase(
      { format: 'physical', status: 'purchased', order_reference: '1', observed_at: midday },
      'Joshin',
    ),
    null,
  );
  for (const status of ['cancelled', 'refunded'])
    assert.equal(
      model.receiptPurchase(
        { format: 'digital', status, order_reference: '1', observed_at: midday },
        'Steam',
      ),
      null,
      `a ${status} order fills in nothing`,
    );
  assert.equal(
    model.receiptPurchase(
      { format: 'unknown', status: 'purchased', order_reference: '1', observed_at: midday },
      'Joshin',
    ),
    null,
  );
}
// Whether a chosen folder is sent as music: never guessed while the page's
// collection is still loading, so a folder of albums is not sent as one.
{
  const music = { binding: { state: 'assigned', module: 'org.junk.music' } },
    games = { binding: { state: 'assigned', module: 'org.junk.games' } };
  const asks = (value) => value?.binding.module === 'org.junk.music';
  assert.equal(
    model.folderLayoutAsked([], 'c1', undefined, asks),
    undefined,
    'a collection still loading is not taken as "not music"',
  );
  assert.equal(model.folderLayoutAsked([], 'c1', music, asks), true);
  assert.equal(model.folderLayoutAsked([], 'c1', games, asks), false);
  assert.equal(
    model.folderLayoutAsked([], '', undefined, asks),
    false,
    'with no collection chosen the plain type answers',
  );
  // A finished check answers from its own plans, whatever the collection.
  assert.equal(
    model.folderLayoutAsked(
      [{ music_actions_available: true }, { music_actions_available: true }],
      'c1',
      undefined,
      asks,
    ),
    true,
  );
  assert.equal(
    model.folderLayoutAsked(
      [{ music_actions_available: true }, { music_actions_available: false }],
      'c1',
      music,
      asks,
    ),
    false,
  );
}
// Switching collections from the check: what goes along.
{
  const inbox = (name, skipped = false) => ({
    skipped,
    package: { source: { kind: 'inbox', label: 'rips', package_name: name } },
  });
  const browser = (name) => ({
    package: { source: { kind: 'browser', label: null, package_name: name } },
  });
  assert.deepEqual(
    model.carryCheck([inbox('A'), inbox('B', true)], []),
    { kind: 'inbox', label: 'rips', names: ['A'] },
    'skipped server folders stay behind',
  );
  assert.deepEqual(
    model.carryCheck([inbox('A', true)], []),
    { kind: 'nothing' },
    'every folder skipped: nothing to take',
  );
  assert.deepEqual(
    model.carryCheck([browser('A')], []),
    { kind: 'reselect' },
    'files the browser no longer holds must be chosen again first',
  );
  const files = [{ webkitRelativePath: 'A/1.flac' }];
  assert.deepEqual(model.carryCheck([browser('A')], files), { kind: 'files', files, folder: true });
  // Hand-overs expire.
  assert.equal(model.freshCarry({ value: 1, at: 0 }, model.carryKeptMs), 1);
  assert.equal(
    model.freshCarry({ value: 1, at: 0 }, model.carryKeptMs + 1),
    undefined,
    'an old hand-over is dropped',
  );
  assert.equal(model.freshCarry(undefined, 0), undefined);
}
// A server folder is called empty only after its listing answered; before
// that it is loading, and a search with no rows is "no match", not empty.
{
  const notice = (extra) =>
    model.folderListNotice({ answered: false, failed: false, count: 0, query: '', ...extra });
  assert.equal(notice({}), 'loading');
  assert.equal(notice({ query: 'night' }), 'loading');
  assert.equal(notice({ answered: true }), 'empty');
  assert.equal(notice({ answered: true, query: 'night' }), 'no_match');
  assert.equal(notice({ answered: true, count: 2 }), null);
  assert.equal(notice({ failed: true }), null, 'a failed read shows its error instead');
}
console.log(
  'Add sources model passed: source choice, dropped folders and files, refusals, receipt purchase details and music folder layout once the collection is known.',
);
