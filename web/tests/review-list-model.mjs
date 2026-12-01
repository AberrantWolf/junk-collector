import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import assert from 'node:assert/strict';
const result = await build({
  entryPoints: [fileURLToPath(new URL('../src/review/review-list.ts', import.meta.url))],
  bundle: true,
  write: false,
  format: 'esm',
});
const {
  groupingAllowed,
  maxGroupedAlbums,
  reviewTab,
  filtersHideImports,
  tabCount,
  offeredReasons,
  splitReason,
  niceToHaveOnly,
} = await import(
  'data:text/javascript;base64,' + Buffer.from(result.outputFiles[0].text).toString('base64')
);

// The registry decides which types combine entries; here only music does.
const combines = (module) => module === 'org.junk.music';
const music = (count, collection = () => 'c1') =>
  Array.from({ length: count }, (_, index) => ({
    module: 'org.junk.music',
    collection_id: collection(index),
  }));
assert.equal(groupingAllowed(music(1), combines), false, 'one entry cannot be grouped');
assert.equal(groupingAllowed(music(2), combines), true);
assert.equal(
  groupingAllowed(music(maxGroupedAlbums), combines),
  true,
  'the server limit itself is allowed',
);
assert.equal(
  groupingAllowed(music(maxGroupedAlbums + 1), combines),
  false,
  'the button must match the server limit',
);
assert.equal(
  groupingAllowed(
    music(2, (index) => 'c' + index),
    combines,
  ),
  false,
  'entries from different collections cannot be grouped',
);
assert.equal(
  groupingAllowed([...music(1), { module: 'org.junk.games', collection_id: 'c1' }], combines),
  false,
  'only types that combine entries can be grouped',
);

// Three lists; the nice-to-haves switch rides on the tab, and old links open Needs you.
for (const tab of ['needs', 'polish', 'progress', 'added']) assert.equal(reviewTab(tab), tab);
for (const old of ['all', '', 'nonsense'])
  assert.equal(reviewTab(old), 'needs', `"${old}" opens Needs you`);
// Each tab's number is the rows its list shows.
const counts = {
  needs_you: 3,
  needs_you_with_polish: 8,
  nice_to_haves: 5,
  working: 2,
  done_recently: 4,
  needs_you_entries: 2,
  needs_you_imports: 1,
  setup: 0,
  setup_systems: [],
};
assert.equal(tabCount('needs', 'needs', counts), 3);
assert.equal(
  tabCount('needs', 'polish', counts),
  8,
  'with nice-to-haves shown, Needs you counts them',
);
assert.equal(tabCount('progress', 'polish', counts), 2);
assert.equal(tabCount('added', 'needs', counts), 4);
// Only a catalog wait, which is about entries, hides imports that never
// became entries; search and reason narrow them on the server instead.
assert.equal(filtersHideImports({ system: '' }), false);
assert.equal(filtersHideImports({ system: 'gb' }), true);

// The reason filter: one type offers bare codes; several types name the type
// in each value, so a code they share stays one type's filter.
const option = (code, level = 'decision') => ({ code, level, label: code });
const musicType = {
  module: 'org.junk.music',
  label: 'Music',
  reasons: [
    option('no_match'),
    option('missing_artwork', 'polish'),
    option('import_failed', 'blocked'),
  ],
};
const gamesType = {
  module: 'org.junk.games',
  label: 'Video games',
  reasons: [option('no_match'), option('no_catalog', 'setup')],
};
const values = (groups) => groups.flatMap((group) => group.options.map((o) => o.value));
assert.deepEqual(
  values(offeredReasons([musicType], false)),
  ['no_match', 'import_failed'],
  'nice-to-haves only while shown',
);
assert.deepEqual(values(offeredReasons([musicType], true)), [
  'no_match',
  'missing_artwork',
  'import_failed',
]);
const both = values(offeredReasons([musicType, gamesType], false));
assert.deepEqual(
  both,
  ['org.junk.music:no_match', 'org.junk.music:import_failed', 'org.junk.games:no_match'],
  'setup reasons have their own notice',
);
assert.equal(
  new Set(both).size,
  both.length,
  'each option is one choice, so the select cannot jump to another type',
);
assert.deepEqual(splitReason('org.junk.games:no_match'), {
  module: 'org.junk.games',
  code: 'no_match',
});
assert.deepEqual(splitReason('no_match'), { module: '', code: 'no_match' });
assert.deepEqual(splitReason(''), { module: '', code: '' });
// Nice-to-have rows are those whose every reason is a nice-to-have.
assert.equal(niceToHaveOnly([option('missing_artwork', 'polish')]), true);
assert.equal(niceToHaveOnly([option('missing_artwork', 'polish'), option('no_match')]), false);
assert.equal(niceToHaveOnly([]), false, 'a row still updating is not marked');
// Queue mode. A stand-in for the server's Needs you list: rows sorted by id,
// a cursor naming the last row a page held (so, as on the server, a row that
// leaves the list does not shift a cursor), and a request log.
const queue = await build({
  entryPoints: [fileURLToPath(new URL('../src/review/review-queue.ts', import.meta.url))],
  bundle: true,
  write: false,
  format: 'esm',
});
const { encodeQueue, decodeQueue, startQueue, look, previous, queueReturn } = await import(
  'data:text/javascript;base64,' + Buffer.from(queue.outputFiles[0].text).toString('base64')
);
const { needsEntriesPath, needsCountsPath, needsEntryCount } = await import(
  'data:text/javascript;base64,' + Buffer.from(result.outputFiles[0].text).toString('base64')
);
function server(ids) {
  // Rows sort by key; an entry that is renamed or changes level gets a new
  // key and moves. `item_id` narrows the list to one entry.
  const list = { rows: ids.map((id) => ({ id, key: id })), requests: [], refuseOnce: new Set() };
  Object.defineProperty(list, 'ids', {
    get: () => list.rows.map((row) => row.id),
    set: (value) => {
      list.rows = list.rows.filter((row) => value.includes(row.id));
    },
  });
  list.move = (id, key) => {
    list.rows.find((row) => row.id === id).key = key;
  };
  list.read = async (path) => {
    const url = new URL(path, 'http://host.example');
    list.requests.push(url);
    assert.equal(url.pathname, '/library-care/metadata');
    const item = url.searchParams.get('item_id');
    if (item)
      return {
        items: list.rows.filter((row) => row.id === item).map(({ id }) => ({ id })),
        next_cursor: null,
      };
    const cursor = url.searchParams.get('cursor');
    if (cursor && list.refuseOnce.delete(cursor))
      throw Object.assign(new Error('changed'), { status: 409 });
    const limit = Number(url.searchParams.get('limit'));
    assert.ok(limit >= 1 && limit <= 200, 'pages stay within the server limit');
    const after = cursor ? cursor.slice(1) : '';
    const rest = [...list.rows]
      .sort((x, y) => (x.key < y.key ? -1 : 1))
      .filter((row) => row.key > after);
    const items = rest.slice(0, limit);
    return {
      items: items.map(({ id }) => ({ id })),
      next_cursor: rest.length > limit ? '@' + items.at(-1).key : null,
    };
  };
  return list;
}
const filters = {
  collection: 'c1',
  search: 'blue',
  reason: 'org.junk.games:no_match',
  system: '',
  intake: 'i1',
};
const first = decodeQueue(startQueue(filters, 'needs'));
assert.deepEqual(decodeQueue(encodeQueue(first)), first, 'a queue survives the address');
assert.equal(first.at, 1);
assert.equal(first.after, '');
assert.deepEqual(
  decodeQueue(encodeQueue({ ...first, passed: ['x', 'y'] })).passed,
  ['x', 'y'],
  'passed entries survive the address',
);
for (const bad of ['', 'l=all&n=1', 'l=needs&n=0', 'l=needs&n=x', 'l=polish'])
  assert.equal(decodeQueue(bad), undefined, `${bad || 'nothing'} names no queue`);
// The queue asks for Review's own list, with the same filters.
const asked = new URL(
  needsEntriesPath({ ...filters, polish: true }, '@x', 1),
  'http://host.example',
).searchParams;
assert.deepEqual(Object.fromEntries(asked), {
  collection_id: 'c1',
  intake_id: 'i1',
  search: 'blue',
  reason: 'no_match',
  module: 'org.junk.games',
  limit: '1',
  needs_attention: 'true',
  include_polish: 'true',
  cursor: '@x',
});
assert.equal(
  needsCountsPath({ collection: '', search: '', reason: '', system: '', intake: '' }),
  '/review/counts',
);
assert.equal(
  needsEntryCount({ needs_you_entries: 4, nice_to_haves: 2 }, false),
  4,
  'imports without an entry are not steps',
);
assert.equal(needsEntryCount({ needs_you_entries: 4, nice_to_haves: 2 }, true), 6);
// Back to Review as it was.
assert.deepEqual(queueReturn({ ...first, list: 'polish' }), {
  page: 'metadata',
  collection: 'c1',
  search: 'blue',
  tab: 'polish',
  reason: 'org.junk.games:no_match',
  system: '',
  intake: 'i1',
  item: '',
  ingest: '',
  group: '',
  batch: '',
});

// Done, next walks the list in order and stops at its end.
{
  const list = server(['a', 'b', 'c']);
  let state = first,
    current = 'a';
  const seen = ['a'];
  for (;;) {
    const where = await look(state, current, list.read);
    assert.equal(where.place, 'here');
    if (!where.next) break;
    state = where.next.queue;
    current = where.next.id;
    seen.push(current);
    assert.equal(state.at, seen.length);
  }
  assert.deepEqual(seen, ['a', 'b', 'c']);
}
// An entry fixed on its step leaves the list: the next entry takes its
// place at the same step, and the one after is still reachable.
{
  const list = server(['a', 'b', 'c', 'd']);
  const at2 = (await look(first, 'a', list.read)).next;
  assert.equal(at2.id, 'b');
  list.ids = list.ids.filter((id) => id !== 'b');
  const gone = await look(at2.queue, 'b', list.read);
  assert.equal(gone.place, 'gone');
  assert.equal(gone.next.id, 'c');
  assert.equal(gone.next.queue.at, 2, 'the step stays where it was');
  const then = await look(gone.next.queue, 'c', list.read);
  assert.equal(then.place, 'here');
  assert.equal(then.next.id, 'd');
  assert.equal(then.next.queue.at, 3);
  // The last one fixed too: nothing after it.
  list.ids = ['a', 'c'];
  const end = await look(then.next.queue, 'd', list.read);
  assert.equal(end.place, 'gone');
  assert.equal(end.next, undefined);
  // An emptied list has nothing to move to.
  list.ids = [];
  const empty = await look(first, 'a', list.read);
  assert.deepEqual([empty.place, empty.next], ['gone', undefined]);
}
// A step reads at most two one-row pages, however long the list.
{
  const list = server(Array.from({ length: 5000 }, (_, n) => String(n).padStart(5, '0')));
  const where = await look(first, '00000', list.read);
  assert.ok(list.requests.length <= 2);
  list.requests.length = 0;
  const later = await look(where.next.queue, '00001', list.read);
  assert.equal(later.next.id, '00002');
  assert.ok(
    list.requests.length <= 2 &&
      list.requests.every((url) => url.searchParams.get('limit') === '1'),
    'no step loads the list',
  );
}
// Previous goes one step back, and from the first step nowhere.
{
  const list = server(['a', 'b', 'c', 'd']);
  const two = (await look(first, 'a', list.read)).next;
  const three = (await look(two.queue, 'b', list.read)).next;
  const back = await previous(three.queue, list.read);
  assert.equal(back.id, 'b');
  assert.deepEqual(back.queue, two.queue);
  assert.equal(await previous(first, list.read), undefined);
  // After earlier rows left, Previous goes to what is one step back now, or nowhere.
  list.ids = ['c', 'd'];
  assert.equal((await previous(three.queue, list.read)).id, 'd');
  list.ids = ['d'];
  assert.equal(await previous(three.queue, list.read), undefined);
}
// A cursor the server refuses is found again from the step number; a
// second refusal is reported, not retried for ever.
{
  const list = server(['a', 'b', 'c', 'd']);
  const three = (await look((await look(first, 'a', list.read)).next.queue, 'b', list.read)).next;
  list.refuseOnce.add(three.queue.after);
  const where = await look(three.queue, 'c', list.read);
  assert.equal(where.place, 'here');
  assert.equal(where.next.id, 'd');
  // The place found again is kept: reading from it again does not count from the start.
  list.requests.length = 0;
  await look(where.state, 'c', list.read);
  assert.ok(
    list.requests.length <= 2 &&
      list.requests.every((url) => url.searchParams.get('limit') === '1'),
  );
  const always = server(['a', 'b', 'c', 'd']);
  always.read = async () => {
    throw Object.assign(new Error('changed'), { status: 409 });
  };
  await assert.rejects(look(three.queue, 'c', always.read));
}
// An entry that moves within the list (a fixed reason, a new name or
// match) is said to be still in it, not gone, and does not come round again.
{
  const list = server(['a', 'b', 'c', 'd']);
  const two = (await look(first, 'a', list.read)).next;
  assert.equal(two.id, 'b');
  list.move('b', 'z');
  const moved = await look(two.queue, 'b', list.read);
  assert.equal(moved.place, 'moved');
  assert.equal(moved.next.id, 'c');
  assert.equal(moved.next.queue.at, 2);
  let state = moved.next.queue,
    current = 'c';
  const seen = [];
  for (;;) {
    const where = await look(state, current, list.read);
    seen.push(current);
    if (!where.next) break;
    state = where.next.queue;
    current = where.next.id;
  }
  assert.deepEqual(seen, ['c', 'd'], 'a passed entry is not shown again');
  // It still counts as passed after the address is read back.
  assert.deepEqual(decodeQueue(encodeQueue(state)).passed, ['b']);
}
// A passed entry that now stands before a later step still counts: the step
// is the row's place in the list, so "N of M" reaches M and Previous opens
// the entry shown before, not the passed one.
{
  const list = server(['a', 'b', 'c', 'd']);
  const two = (await look(first, 'a', list.read)).next;
  list.move('b', 'cc');
  const moved = await look(two.queue, 'b', list.read);
  assert.equal(moved.next.id, 'c');
  assert.equal(moved.next.queue.at, 2);
  const after = await look(moved.next.queue, 'c', list.read);
  assert.equal(after.next.id, 'd');
  assert.equal(after.next.queue.at, 4, 'the passed entry before d is counted');
  const back = await previous(after.next.queue, list.read);
  assert.equal(back.id, 'c', 'Previous steps over the passed entry');
  assert.equal(back.queue.at, 2);
  const again = await look(back.queue, 'c', list.read);
  assert.equal(again.next.id, 'd');
  assert.equal(again.next.queue.at, 4);
}
// A refused cursor on a list that has become shorter than the step starts
// again from the first row instead of saying nothing is left.
{
  const list = server(['a', 'b', 'c', 'd']);
  const three = (await look((await look(first, 'a', list.read)).next.queue, 'b', list.read)).next;
  list.refuseOnce.add(three.queue.after);
  list.ids = ['c'];
  const where = await look(three.queue, 'c', list.read);
  assert.equal(where.place, 'here');
  assert.equal(where.state.at, 1);
  list.rows = [
    { id: 'a', key: 'a' },
    { id: 'x', key: 'x' },
  ];
  list.refuseOnce.add(three.queue.after);
  const other = await look(three.queue, 'c', list.read);
  assert.equal(other.place, 'gone');
  assert.equal(other.next.id, 'a');
  assert.equal(other.next.queue.at, 1);
}
// Ticks follow the list: a row's latest version, and none for rows gone.
{
  const { shownSelection, acceptableShown } = await import(
    'data:text/javascript;base64,' + Buffer.from(result.outputFiles[0].text).toString('base64')
  );
  const a = { id: 'a', reasons: [] },
    b = { id: 'b', reasons: [] },
    a2 = { id: 'a', reasons: [{ code: 'no_match' }] };
  const ticked = [a, b];
  assert.equal(
    shownSelection(ticked, [a, b, { id: 'c' }]),
    ticked,
    'nothing changed: the same ticks',
  );
  assert.deepEqual(
    shownSelection(ticked, [a2]),
    [a2],
    'a row that left the list loses its tick; a changed row is its new self',
  );
  // Accept as is accepts only reasons that were shown and still can be accepted.
  const can = (reason) => reason.ok;
  const now = [
    { code: 'shown', ok: true },
    { code: 'new', ok: true },
    { code: 'needs_fix', ok: false },
  ];
  const chosen = acceptableShown(
    [{ code: 'shown' }, { code: 'needs_fix' }, { code: 'fixed_since' }],
    now,
    can,
  );
  assert.deepEqual(
    chosen.accept.map((r) => r.code),
    ['shown'],
    'a reason that appeared later is never accepted',
  );
  assert.equal(chosen.unseen, 1);
  assert.equal(chosen.needsFix, 1, 'a shown reason that needs a fix is counted');
  assert.deepEqual(
    acceptableShown([], now, can),
    { accept: [], unseen: 3, needsFix: 0, resolved: false },
    'a row showing no reasons accepts nothing',
  );
  assert.equal(
    acceptableShown([{ code: 'gone' }], [], can).resolved,
    true,
    'every shown reason settled elsewhere: nothing left to do',
  );
}
// What Accept as is says afterwards: rows still updating are named as
// updating, never as having new reasons or needing a fix.
{
  const { acceptSummary } = await import(
    'data:text/javascript;base64,' + Buffer.from(result.outputFiles[0].text).toString('base64')
  );
  const none = { accepted: 0, updating: 0, unseen: 0, needsFix: 0 };
  assert.equal(acceptSummary({ ...none, accepted: 2 }), '', 'all accepted: nothing more to say');
  const updatingOnly = acceptSummary({ ...none, updating: 2 });
  assert.match(updatingOnly, /still updating/);
  assert.doesNotMatch(
    updatingOnly,
    /need a fix|appeared after/,
    'updating rows are not blamed on new or unfixable reasons',
  );
  const mixed = acceptSummary({ accepted: 1, updating: 1, unseen: 0, needsFix: 0 });
  assert.match(mixed, /still updating/);
  assert.doesNotMatch(mixed, /appeared after/);
  assert.match(
    acceptSummary({ ...none, needsFix: 1 }),
    /need a fix/,
    'only unfixable reasons: they need a fix',
  );
  assert.match(acceptSummary({ ...none, accepted: 1, unseen: 1 }), /appeared after/);
  const settled = acceptSummary({ ...none, resolved: 1 });
  assert.match(settled, /already settled/);
  assert.doesNotMatch(
    settled,
    /need a fix/,
    'reasons settled elsewhere are not said to need a fix',
  );
}
console.log(
  'Review list decisions match what grouping accepts and what the lists show; the queue walks the list without loading it.',
);
