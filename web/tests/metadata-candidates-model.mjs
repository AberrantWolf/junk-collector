import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadSource } from './support/load-source.mjs';
const { resumableLookup } = await loadSource('entry/metadata-candidates');
const music = 'org.junk.music';
const candidate = (id, extra = {}) => ({
  identity: {
    provider: 'org.junk.providers.musicbrainz',
    provider_record_id: id,
    provider_record_version: null,
  },
  title: { value: `Album ${id}` },
  subtitle: null,
  selected: false,
  accepted_automatically: false,
  unmatched: false,
  current: false,
  strength: 'name',
  ...extra,
});
const options = { module: music, showOthers: false, search: '', limit: 10 };

test('a reload follows a running lookup, or offers the newest retryable one unless dismissed', () => {
  const lookup = (id, state, retryable = false) => ({ job: { id, state, retryable } });
  assert.equal(
    resumableLookup([lookup('new', 'failed', true), lookup('old', 'running')], new Set()).job.id,
    'old',
  );
  assert.equal(
    resumableLookup([lookup('new', 'failed', true)], new Set(['new'])),
    undefined,
    'a dismissed failed lookup came back',
  );
  assert.equal(
    resumableLookup([lookup('new', 'completed'), lookup('old', 'failed', true)], new Set()),
    undefined,
    'only the newest lookup is offered for retry',
  );
});
