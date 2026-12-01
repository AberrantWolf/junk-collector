// Model tests for Settings → This collection → People: what changing your
// own access warns about, and when the list may be read again afterwards.
import assert from 'node:assert/strict';
import test from 'node:test';
import { loadSource } from './support/load-source.mjs';

const { ownAccessLoss, stillManages } = await loadSource('settings/people-changes');

test('own role changes warn before losing access and guard post-change reads', () => {
  // Stepping down or leaving always asks; keeping or raising your role does not.
  for (const [current, next] of [
    ['owner', 'curator'],
    ['owner', 'viewer'],
    ['curator', 'viewer'],
    ['owner', null],
    ['curator', null],
    ['viewer', null],
  ])
    assert.ok(ownAccessLoss(current, next), `${current} → ${next} asks first`);
  for (const [current, next] of [
    ['owner', 'owner'],
    ['curator', 'curator'],
    ['curator', 'owner'],
    ['viewer', 'curator'],
  ])
    assert.equal(ownAccessLoss(current, next), undefined, `${current} → ${next} loses nothing`);
  // What is lost differs: an Owner becoming Curator keeps editing entries.
  assert.notEqual(ownAccessLoss('owner', 'curator'), ownAccessLoss('owner', 'viewer'));
  assert.notEqual(ownAccessLoss('owner', 'curator'), ownAccessLoss('curator', 'viewer'));

  // Only an Owner may read the list again after changing their own access.
  assert.equal(stillManages('owner'), true);
  for (const next of ['curator', 'viewer', null]) assert.equal(stillManages(next), false);
});
