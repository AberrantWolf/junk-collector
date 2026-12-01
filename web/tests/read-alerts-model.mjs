// A background read's alert lasts until that same read succeeds again.
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import assert from 'node:assert/strict';
const source = fileURLToPath(new URL('../src/', import.meta.url));
const result = await build({
  stdin: {
    contents: `export {readFailed,readSucceeded,readAlert} from './shared/read-alerts';`,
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
const { readFailed, readSucceeded, readAlert } = await import(
  'data:text/javascript;base64,' + Buffer.from(result.outputFiles[0].text).toString('base64')
);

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
console.log('Read alerts clear when their read succeeds again.');
