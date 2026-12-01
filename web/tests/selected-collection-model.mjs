// Model tests for the shell's read of the collection the address names, and
// for what Add shows while it waits on it: unknown, loading, failed, retry.
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import assert from 'node:assert/strict';
const source = fileURLToPath(new URL('../src/', import.meta.url));
const result = await build({
  stdin: {
    contents: `export * from './shared/selected-collection-model';`,
    resolveDir: source,
    loader: 'ts',
  },
  bundle: true,
  write: false,
  format: 'esm',
  platform: 'neutral',
});
const model = await import(
  'data:text/javascript;base64,' + Buffer.from(result.outputFiles[0].text).toString('base64')
);
const step = (state, ...events) => events.reduce(model.selectedRead, state);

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

// Retry after a failure starts a new attempt, so a fresh request runs even
// after the last one used up its own tries; it clears the old error.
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
// Retry does nothing unless the read failed.
assert.equal(step(loading, { kind: 'retry' }), loading);
assert.equal(step(step(loading, { kind: 'found' }), { kind: 'retry' }).status, 'found');
// Leaving the collection clears the failure but keeps counting attempts.
const reset = step(failed, { kind: 'reset' });
assert.deepEqual([reset.status, reset.error, reset.attempt], ['idle', '', failed.attempt]);

// What Add shows: nothing once the type is known, whatever the read did;
// otherwise the failure (with Retry) or a loading line, never a silent wait.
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
// The shell's failure notice shows only while the collection is unknown:
// a failed read of a collection the page already has (the list held it, and
// a sidebar search then left it out) changes nothing the page needs.
assert.equal(
  model.showsReadFailure(failed, false),
  true,
  'unknown collection: say the read failed',
);
assert.equal(model.showsReadFailure(failed, true), false, 'already known: no notice');
assert.equal(model.showsReadFailure(loading, false), false, 'nothing failed yet');
console.log(
  'Selected collection model passed: when it is read, loading, found, failed, retry as a new attempt, reset, the shell notice only while unknown, and what Add shows while it waits.',
);
