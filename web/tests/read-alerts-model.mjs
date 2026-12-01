// A background read's alert lasts until that same read succeeds again.
import assert from 'node:assert/strict';
import test from 'node:test';
import { loadSource } from './support/load-source.mjs';

const { readFailed, readSucceeded, readAlert } = await loadSource('shared/read-alerts', {
  allow: ['runtime', 'react'],
});

test('read alerts deduplicate and clear when each read succeeds again', () => {
  const none = new Map();
  assert.equal(readAlert(none), '', 'nothing failed: no alert');
  const one = readFailed(none, 'list', 'The server could not be reached.');
  assert.equal(readAlert(one), 'The server could not be reached.');
  assert.equal(
    readFailed(one, 'list', 'The server could not be reached.'),
    one,
    'the same failure again changes nothing',
  );
  const two = readFailed(one, 'counts', 'The server could not be reached.');
  assert.equal(readAlert(two), 'The server could not be reached.', 'one message shows once');
  // The list's next read works: its alert goes, the counts' alert stays.
  const later = readSucceeded(two, 'list');
  assert.equal(readAlert(later), 'The server could not be reached.');
  assert.equal(
    readAlert(readSucceeded(later, 'counts')),
    '',
    'every read works again: the alert is gone',
  );
  assert.equal(readSucceeded(none, 'list'), none, 'a read that never failed changes nothing');
});
