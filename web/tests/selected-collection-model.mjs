// Model tests for the shell's read of the collection the address names, and
// for what Add shows while it waits on it: unknown, loading, failed, retry.
import assert from 'node:assert/strict';
import test from 'node:test';
import { loadSource } from './support/load-source.mjs';

const model = await loadSource('shared/selected-collection-model');
const step = (state, ...events) => events.reduce(model.selectedRead, state);

test('selected collection read state transitions, retry attempts, and wait notices', () => {
  // When to read the collection on its own: not while the list may still show
  // it, but as soon as the list has answered or failed.
  assert.equal(
    model.readsSelected({ collection: 'c1', known: false, listSettled: false }),
    false,
    'waits for the list first',
  );
  assert.equal(
    model.readsSelected({ collection: 'c1', known: false, listSettled: true }),
    true,
    'reads it when the list answered without it, or failed',
  );
  assert.equal(
    model.readsSelected({ collection: 'c1', known: true, listSettled: true }),
    false,
    'the list already has it',
  );
  assert.equal(
    model.readsSelected({ collection: '', known: false, listSettled: true }),
    false,
    'no collection named',
  );

  // A read goes loading, then found or failed.
  const loading = step(model.idleRead, { kind: 'start' });
  assert.equal(loading.status, 'loading');
  assert.equal(step(loading, { kind: 'found' }).status, 'found');
  const failed = step(loading, { kind: 'failed', error: 'Server unavailable.' });
  assert.deepEqual([failed.status, failed.error], ['failed', 'Server unavailable.']);

  // Retry after a failure starts a new attempt.
  const retried = step(failed, { kind: 'retry' });
  assert.deepEqual(
    [retried.status, retried.error, retried.attempt],
    ['loading', '', failed.attempt + 1],
  );
  assert.equal(
    step(retried, { kind: 'failed', error: 'Again.' }, { kind: 'retry' }).attempt,
    failed.attempt + 2,
    'each retry is a new attempt',
  );
  assert.equal(step(loading, { kind: 'retry' }), loading);
  assert.equal(step(step(loading, { kind: 'found' }), { kind: 'retry' }).status, 'found');
  const reset = step(failed, { kind: 'reset' });
  assert.deepEqual([reset.status, reset.error, reset.attempt], ['idle', '', failed.attempt]);

  // What Add shows while waiting on the selected collection.
  assert.deepEqual(model.collectionWait(true, failed), { kind: 'ready' });
  assert.deepEqual(model.collectionWait(false, failed), {
    kind: 'failed',
    error: 'Server unavailable.',
  });
  assert.deepEqual(model.collectionWait(false, loading), { kind: 'loading' });
  assert.deepEqual(
    model.collectionWait(false, model.idleRead),
    { kind: 'loading' },
    'before the read starts the page says it is loading',
  );
  assert.deepEqual(
    model.collectionWait(false, retried),
    { kind: 'loading' },
    'a retry shows loading again',
  );
  assert.equal(
    model.showsReadFailure(failed, false),
    true,
    'unknown collection: say the read failed',
  );
  assert.equal(model.showsReadFailure(failed, true), false, 'already known: no notice');
  assert.equal(model.showsReadFailure(loading, false), false, 'nothing failed yet');
});
