// Model tests for grouping, skipping and shared purchase details on the Add
// page's check step. Grouping must never lose a folder or mix up whose files
// go where: every folder keeps its place, leaves a group back to where it was
// going, ticks never split a group, and a skipped folder is never sent.
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import assert from 'node:assert/strict';
const source = fileURLToPath(new URL('../src/', import.meta.url));
const result = await build({
  stdin: {
    contents: `export * from './imports/add-grouping-model'; export {checkSummary,folderKey,withFolderIds} from './imports/add-model';`,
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
const model = await import(
  'data:text/javascript;base64,' + Buffer.from(result.outputFiles[0].text).toString('base64')
);

const file = (name, bytes = 10) => ({ name, bytes, sha256: null });
const folder = (name, files = [file(`${name}/01.flac`)], extra = {}) => ({
  package: {
    source: { kind: 'inbox', label: 'Drop', package_name: name },
    files,
    anchor_file_index: null,
  },
  destination: { destination: 'separate' },
  ...extra,
});
const plan = (name, extra = {}) => ({
  position: 0,
  source: { kind: 'inbox', label: 'Drop', package_name: name },
  files: [],
  default_title: name,
  anchors: [],
  blockers: [],
  analysis_available: true,
  metadata_available: true,
  artwork_available: true,
  preparation_available: false,
  preparation_reason: null,
  music_actions_available: true,
  music_layout: { tracks: [{ file_name: '01.flac' }], needs_attention: false, notices: [] },
  ...extra,
});
const item = { id: 'item-1', title: 'Old Album', revision: 3, collection_id: 'c' };
const existing = {
  destination: 'existing',
  item_id: 'item-1',
  expected_revision: 3,
  copy_key: 'Digital purchase',
};
const list = () =>
  model.withFolderIds([
    folder('A (Disc 1)'),
    folder('A (Disc 2)'),
    folder('B'),
    folder('C', [file('C/notes.txt')]),
    folder('D', [file('D/01.wav'), file('D/disc.cue')], {
      destination: existing,
      destinationItem: item,
    }),
  ]);
// As the server plans them: C has no audio and D is a CD rip (a .cue sheet),
// so neither has a music layout.
const plans = () =>
  ['A (Disc 1)', 'A (Disc 2)', 'B', 'C', 'D'].map((name) =>
    plan(name, name === 'C' || name === 'D' ? { music_layout: null } : {}),
  );
const keyOf = (entry) => model.groupKeyOf(entry);

// Grouping keeps every folder, in place, and gives each one the same group.
{
  const before = list();
  const after = model.groupFolders(before, [0, 1], 'g1', 'A');
  assert.equal(after.length, before.length);
  assert.deepEqual(
    after.map(model.folderKey),
    before.map(model.folderKey),
    'no folder moves or changes identity',
  );
  assert.deepEqual(
    after.map((entry) => entry.package),
    before.map((entry) => entry.package),
    'no file changes folder',
  );
  assert.equal(keyOf(after[0]), 'g1');
  assert.equal(keyOf(after[1]), 'g1');
  assert.equal(keyOf(after[2]), undefined);
  assert.equal(after[0].destination.title, 'A');
  // Fewer than two folders is not a group.
  assert.equal(keyOf(model.groupFolders(before, [2], 'g')[2]), undefined);
}

// A group shows as one row, placed with its most pressing folder.
{
  const grouped = model.groupFolders(list(), [0, 1], 'g1');
  const summary = model.checkSummary(grouped, plans());
  const units = model.checkUnits(grouped, summary, new Set());
  const groups = [...units.decide, ...units.noted, ...units.ready].filter(
    (unit) => unit.kind === 'group',
  );
  assert.equal(groups.length, 1);
  assert.deepEqual(groups[0].positions, [0, 1]);
  // Every folder is in exactly one row.
  const shown = [...units.decide, ...units.noted, ...units.ready]
    .flatMap(model.unitPositions)
    .sort();
  assert.deepEqual(shown, [0, 1, 2, 3, 4]);
  // A folder of the group that needs a decision brings the whole group with it.
  const stuck = plans();
  stuck[1] = { ...stuck[1], music_layout: { ...stuck[1].music_layout, needs_attention: true } };
  const tense = model.checkUnits(grouped, model.checkSummary(grouped, stuck), new Set());
  assert.ok(tense.decide.some((unit) => unit.kind === 'group'));
  assert.ok(!tense.ready.some((unit) => unit.kind === 'group'));
}

// Adding a folder to a whole group grows that group under its own key, so a
// suggested title stays a suggestion. Taking part of a group makes a new one.
{
  const suggested = model.groupFolders(list(), [0, 1], 'a', 'A');
  const grown = model.groupFolders(suggested, [0, 1, 2], 'new');
  assert.deepEqual(grown.slice(0, 3).map(keyOf), ['a', 'a', 'a']);
  assert.equal(grown[2].destination.title, 'A');
  const three = model.groupFolders(list(), [0, 1, 2], 'a', 'A');
  const part = model.groupFolders(three, [1, 3], 'new');
  assert.deepEqual(part.map(keyOf), ['a', 'new', 'a', 'new', undefined]);
}

// Undoing a group puts each folder back where it was going, including an
// existing entry it had been added to.
{
  const grouped = model.groupFolders(list(), [2, 4], 'g2');
  assert.equal(
    grouped[4].destinationItem,
    undefined,
    'a grouped folder is not also added elsewhere',
  );
  const undone = model.ungroup(grouped, 'g2');
  assert.deepEqual(undone[2].destination, { destination: 'separate' });
  assert.deepEqual(undone[4].destination, existing);
  assert.equal(undone[4].destinationItem.id, 'item-1');
  assert.equal(undone[4].beforeGroup, undefined);
  // Regrouping a grouped folder still remembers its first destination.
  const moved = model.groupFolders(model.groupFolders(list(), [3, 4], 'g3'), [0, 4], 'g4');
  assert.deepEqual(model.takeOutOfGroup(moved, 4)[4].destination, existing);
}

// Skipping or taking out one folder of a group of two undoes the group; of a
// group of three, the other two stay together.
{
  const pair = model.groupFolders(list(), [0, 1], 'g1');
  const skipped = model.skipFolder(pair, 1);
  assert.equal(skipped[1].skipped, true);
  assert.equal(keyOf(skipped[1]), undefined, 'a skipped folder leaves its group');
  assert.equal(keyOf(skipped[0]), undefined, 'a group of one is undone');
  assert.equal(skipped.length, 5, 'nothing is removed from the list');
  const out = model.takeOutOfGroup(pair, 0);
  assert.equal(keyOf(out[0]), undefined);
  assert.equal(keyOf(out[1]), undefined);
  const three = model.groupFolders(list(), [0, 1, 2], 'g1');
  const two = model.skipFolder(three, 2);
  assert.equal(keyOf(two[0]), 'g1');
  assert.equal(keyOf(two[1]), 'g1');
  // Moving two of three folders into a new group leaves the third alone.
  const split = model.groupFolders(three, [0, 1].concat([3]), 'g9');
  assert.equal(keyOf(split[2]), undefined, 'the folder left behind is no longer a group of one');
  // A skipped folder is not shown as a row and does not hold Start.
  const stuck = plans();
  stuck[1] = { ...stuck[1], music_layout: { ...stuck[1].music_layout, needs_attention: true } };
  const summary = model.checkSummary(skipped, stuck);
  assert.deepEqual(summary.skipped, [1]);
  assert.equal(summary.blocked, false);
  assert.ok(!summary.decide.includes(1));
  const units = model.checkUnits(skipped, summary, new Set());
  assert.ok(
    ![...units.decide, ...units.noted, ...units.ready].flatMap(model.unitPositions).includes(1),
  );
  // Brought back, it is a plain folder again.
  const back = model.bringBack(skipped, 1);
  assert.equal(back[1].skipped, undefined);
  assert.deepEqual(back[1].destination, { destination: 'separate' });
  // A skipped folder cannot be grouped.
  assert.equal(keyOf(model.groupFolders(skipped, [0, 1], 'g')[0]), undefined);
}

// A group's folders keep their own kind of copy: a download and a CD rip
// are two copies, and a label a folder already had in a group is kept when
// it moves to another group.
{
  const grouped = model.groupFolders(list(), [0, 4], 'g5');
  assert.equal(grouped[0].destination.copy_key, 'Digital purchase');
  assert.equal(grouped[4].destination.copy_key, 'Copy 1');
  assert.deepEqual(model.groupCopies(grouped, [0, 4]), ['Digital purchase', 'Copy 1']);
  const labelled = grouped.map((entry, pos) =>
    pos === 4 ? { ...entry, destination: { ...entry.destination, copy_key: 'Shop copy' } } : entry,
  );
  const moved = model.groupFolders(labelled, [2, 4], 'g6');
  assert.equal(moved[4].destination.copy_key, 'Shop copy');
  assert.equal(
    model.groupKeyOf(moved[0]),
    undefined,
    'the download left alone is no longer a group of one',
  );
}

// Suggestions skip folders that are gone or already grouped, and come back
// when the group is undone.
{
  const suggestion = {
    key: 'a',
    title: 'A',
    members: [
      { index: 0, disc: 1 },
      { index: 1, disc: 2 },
    ],
  };
  const fresh = list();
  assert.equal(model.openSuggestions([suggestion], fresh, new Set()).length, 1);
  assert.equal(
    model.openSuggestions([suggestion], fresh, new Set(['a'])).length,
    0,
    'Keep separate hides it',
  );
  const grouped = model.groupFolders(fresh, [0, 1], 'a', 'A');
  assert.equal(model.openSuggestions([suggestion], grouped, new Set()).length, 0);
  assert.equal(
    model.openSuggestions([suggestion], model.ungroup(grouped, 'a'), new Set()).length,
    1,
  );
  assert.equal(
    model.openSuggestions([suggestion], model.skipFolder(fresh, 1), new Set()).length,
    0,
    'one disc left is no suggestion',
  );
  const three = {
    key: 't',
    title: 'T',
    members: [
      { index: 0, disc: 1 },
      { index: 1, disc: 2 },
      { index: 2, disc: 3 },
    ],
  };
  assert.deepEqual(
    model
      .openSuggestions([three], model.skipFolder(fresh, 2), new Set())[0]
      .members.map((m) => m.index),
    [0, 1],
  );
}

// Purchase details for all go to the downloads still in the check only.
{
  const purchase = {
    store: 'Shop',
    source_url: null,
    date: '2024-01-02',
    cost: { currency: 'EUR', minor_units: 999 },
    order_reference: null,
  };
  const entries = model.skipFolder(list(), 1);
  const all = model.purchaseForAll(entries, plans(), purchase);
  assert.deepEqual(
    all.map((entry) => entry.package.purchase ?? null),
    [purchase, null, purchase, null, null],
  );
  const shared = model.sharedPurchase(all, plans());
  assert.equal(shared.targets, 2);
  assert.deepEqual(shared.value, purchase);
  assert.equal(shared.differing, 0);
  // Details a folder already had are counted, so the form can say it replaces them.
  const mixed = all.map((entry, pos) =>
    pos === 2
      ? { ...entry, package: { ...entry.package, purchase: { ...purchase, store: 'Other' } } }
      : entry,
  );
  assert.equal(model.sharedPurchase(mixed, plans()).differing, 1);
  // An empty form clears the details instead of sending empty ones.
  const blank = { store: null, source_url: null, date: null, cost: null, order_reference: null };
  assert.ok(
    model.purchaseForAll(all, plans(), blank).every((entry) => entry.package.purchase == null),
  );
  // "Not for this receipt" takes back what the receipt filled in, but keeps
  // details the person changed on a folder since.
  const undone = model.withoutPurchase(mixed, purchase);
  assert.deepEqual(
    undone.map((entry) => entry.package.purchase ?? null),
    [null, null, { ...purchase, store: 'Other' }, null, null],
  );
  assert.equal(
    model.withoutPurchase(undone, purchase),
    undone,
    'nothing left to take back: the same list',
  );
  assert.equal(
    model.withoutPurchase(all, null),
    all,
    'a receipt with no details takes nothing back',
  );
}
// A folder ticked before a suggestion groups it keeps no say over that
// group: "Group as one album" acts on whole groups only, so Disc 1 can't be
// pulled away from Disc 2.
{
  const fresh = list();
  const ticked = new Set([model.folderKey(fresh[0]), model.folderKey(fresh[2])]);
  const grouped = model.groupFolders(fresh, [0, 1], 'a', 'A');
  assert.deepEqual(
    model.tickedPositions(grouped, ticked),
    [2],
    'a partly ticked group is left out',
  );
  const after = model.groupFolders(grouped, model.tickedPositions(grouped, ticked), 'new');
  assert.deepEqual(
    after.map(keyOf),
    ['a', 'a', undefined, undefined, undefined],
    'the suggested group stays whole',
  );
  // Ticking the whole group (the group row's tick) still merges it.
  const whole = new Set([...ticked, model.folderKey(grouped[1])]);
  assert.deepEqual(model.tickedPositions(grouped, whole), [0, 1, 2]);
  assert.deepEqual(
    model
      .groupFolders(grouped, model.tickedPositions(grouped, whole), 'new')
      .slice(0, 3)
      .map(keyOf),
    ['a', 'a', 'a'],
  );
  // Skipped folders are never ticked into a group.
  assert.deepEqual(model.tickedPositions(model.skipFolder(fresh, 2), ticked), [0]);
}

// Start import sends every folder except the skipped ones, in order.
{
  const entries = model.skipFolder(model.skipFolder(list(), 1), 3);
  assert.deepEqual(
    model.foldersToSend(
      entries,
      entries.map((entry) => entry.package.source.package_name),
    ),
    ['A (Disc 1)', 'B', 'D'],
  );
}
console.log('grouping model tests passed');
