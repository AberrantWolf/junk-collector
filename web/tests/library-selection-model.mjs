import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import assert from 'node:assert/strict';
const result = await build({
  entryPoints: [
    fileURLToPath(new URL('../src/library/library-selection-model.ts', import.meta.url)),
  ],
  bundle: true,
  write: false,
  format: 'esm',
});
const {
  tickable,
  selectedRows,
  prune,
  toggle,
  tickAll,
  moreToTick,
  selectionActions,
  maxSelected,
  maxGrouped,
  counted,
} = await import(
  'data:text/javascript;base64,' + Buffer.from(result.outputFiles[0].text).toString('base64')
);

const row = (id, extra = {}) => ({
  id,
  collection_id: 'c1',
  module: 'albums',
  title: id,
  can_edit: true,
  deleted: false,
  ...extra,
});
const types = {
  albums: { albumGroups: true, noun: { one: 'album', many: 'albums' } },
  games: { albumGroups: false, noun: { one: 'game', many: 'games' } },
};
const typeOf = (module) =>
  types[module] ?? { albumGroups: false, noun: { one: 'entry', many: 'entries' } };

// Who gets ticks: every action changes the collection.
assert.equal(tickable(row('a'), true), true);
assert.equal(tickable(row('a'), false), false, 'the browsing listener offers no ticks');
assert.equal(tickable(row('a', { can_edit: false }), true), false, 'a viewer gets no ticks');
assert.equal(
  tickable(row('a', { deleted: true }), true),
  false,
  'a removed entry cannot be ticked',
);

const ticks = (...list) => new Map(list.map((r) => [r.id, r]));
const ids = (map) => [...map.keys()];

// The ticked rows follow the list's order, not the order they were ticked.
const rows = [row('a'), row('b'), row('c')];
assert.deepEqual(
  selectedRows(rows, ticks(row('c'), row('a')), true).map((r) => r.id),
  ['a', 'c'],
);
assert.deepEqual(
  selectedRows(rows, ticks(row('a')), false),
  [],
  'losing curation drops the selection',
);
// A ticked row the list hasn't loaded (a new sort started again at page 1)
// still counts, after the loaded ones; a loaded row is used as it is now.
assert.deepEqual(
  selectedRows([row('a')], ticks(row('z'), row('a')), true).map((r) => r.id),
  ['a', 'z'],
);
assert.deepEqual(
  selectedRows([row('a', { deleted: true })], ticks(row('a')), true),
  [],
  'a loaded row that was removed is no longer selected',
);

// An unchanged map stays the same object.
const two = ticks(rows[0], rows[1]);
assert.equal(prune(two, rows, true, true), two);
assert.equal(prune(two, rows, true, false), two);
// With the whole list loaded, a row missing from it has left the list.
assert.deepEqual(ids(prune(two, [row('a'), row('c')], true, true)), ['a']);
// With only part of it loaded (after a new sort), a missing row may be on a
// later page, so it keeps its tick.
assert.deepEqual(ids(prune(two, [row('a'), row('c')], true, false)), ['a', 'b']);
assert.deepEqual(
  ids(prune(two, [row('a'), row('b', { deleted: true })], true, false)),
  ['a'],
  'a row removed elsewhere loses its tick',
);
const renamed = row('a', { title: 'New name' });
assert.equal(
  prune(two, [renamed, row('b')], true, true).get('a'),
  renamed,
  'a loaded row refreshes its copy',
);

// Ticking and unticking; the limit refuses more.
assert.deepEqual(ids(toggle(new Map(), row('a'), true)), ['a']);
assert.deepEqual(ids(toggle(ticks(row('a')), row('a'), false)), []);
const full = ticks(...Array.from({ length: maxSelected }, (_, i) => row('x' + i)));
assert.equal(toggle(full, row('y'), true), full, 'past the limit nothing is added');
assert.equal(
  toggle(full, row('x1'), false).size,
  maxSelected - 1,
  'unticking still works at the limit',
);

// Select all shown adds only tickable rows, keeps earlier ticks, stops at the limit.
const shown = [row('a'), row('b', { can_edit: false }), row('c', { deleted: true })];
assert.deepEqual(ids(tickAll(ticks(row('z')), shown, true)).sort(), ['a', 'z']);
const many = Array.from({ length: maxSelected + 5 }, (_, i) => row('r' + i));
assert.equal(tickAll(new Map(), many, true).size, maxSelected);
assert.equal(moreToTick(ticks(row('z')), shown, true), true);
assert.equal(
  moreToTick(ticks(row('a'), row('z')), shown, true),
  false,
  'every tickable row shown is ticked',
);
assert.equal(moreToTick(full, [row('new')], true), false, 'nothing more at the limit');

// What the ticked set allows.
let actions = selectionActions([row('a'), row('b')], typeOf);
assert.equal(actions.oneCollection, true);
assert.equal(actions.groupOffered, true);
assert.equal(actions.groupReason, '');
assert.deepEqual(actions.noun, { one: 'album', many: 'albums' });
actions = selectionActions([row('a')], typeOf);
assert.equal(actions.groupOffered, true);
assert.notEqual(actions.groupReason, '', 'one album cannot be grouped');
actions = selectionActions([row('a'), row('b', { collection_id: 'c2' })], typeOf);
assert.equal(actions.oneCollection, false, 'lists and grouping work within one collection');
assert.notEqual(actions.groupReason, '');
actions = selectionActions(
  Array.from({ length: maxGrouped + 1 }, (_, i) => row('g' + i)),
  typeOf,
);
assert.notEqual(actions.groupReason, '', 'more than the grouping limit is refused');
actions = selectionActions(
  Array.from({ length: maxGrouped }, (_, i) => row('g' + i)),
  typeOf,
);
assert.equal(actions.groupReason, '', 'exactly the limit can be grouped');
actions = selectionActions([row('a', { module: 'games' }), row('b', { module: 'games' })], typeOf);
assert.equal(actions.groupOffered, false, 'a type without album groups is not offered grouping');
assert.deepEqual(actions.noun, { one: 'game', many: 'games' });
actions = selectionActions([row('a'), row('b', { module: 'games' })], typeOf);
assert.equal(actions.groupOffered, false, 'a mix including such a type is not offered grouping');
assert.deepEqual(actions.noun, { one: 'entry', many: 'entries' }, 'mixed types use the plain noun');
actions = selectionActions(
  [row('a', { module: 'unknown' }), row('b', { module: 'unknown' })],
  typeOf,
);
assert.equal(actions.groupOffered, false, 'an unknown type falls back to no grouping');
assert.equal(selectionActions([], typeOf).groupOffered, false);

assert.equal(counted(1, { one: 'album', many: 'albums' }), '1 album');
assert.equal(counted(3, { one: 'album', many: 'albums' }), '3 albums');
console.log('library selection model: ok');
