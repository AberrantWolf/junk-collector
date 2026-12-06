import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadSource } from './support/load-source.mjs';
const { resumableLookup } = await loadSource('entry/metadata-candidates');

test('a reload follows a running lookup, or offers the newest retryable one unless dismissed', () => {
  const lookup = (id, state, retryable = false, dismissed = false) => ({
    job: { id, state, retryable },
    dismissed,
  });
  assert.equal(
    resumableLookup([lookup('new', 'failed', true), lookup('old', 'running')]).job.id,
    'old',
  );
  assert.equal(
    resumableLookup([lookup('new', 'failed', true, true)]),
    undefined,
    'a dismissed failed lookup came back',
  );
  assert.equal(
    resumableLookup([lookup('new', 'completed'), lookup('old', 'failed', true)]),
    undefined,
    'only the newest lookup is offered for retry',
  );
});
