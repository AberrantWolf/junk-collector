import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadSource } from './support/load-source.mjs';
const {
  intakeBatches,
  intakeBatchLimits: limits,
  albumRoot,
} = await loadSource('imports/intake-plan');
const sized = (count, files = 1, bytes = 1) =>
  Array.from({ length: count }, () => ({ files, bytes }));
const measure = (value) => value;
const sizes = (batches) => batches.map(({ start, end }) => end - start);

test('batches stop at exactly 64 packages, 10,000 files or 12 MiB', () => {
  assert.deepEqual(sizes(intakeBatches(sized(129), 0, measure)), [64, 64, 1]);
  assert.deepEqual(
    sizes(intakeBatches(sized(3, 5000), 0, measure)),
    [2, 1],
    '10,000 files fit; one more does not',
  );
  assert.deepEqual(sizes(intakeBatches(sized(3, 1, limits.bytes / 2), 0, measure)), [2, 1]);
});

test('a package over a limit on its own still goes, alone', () => {
  const batches = intakeBatches(
    [
      { files: 1, bytes: 1 },
      { files: 20000, bytes: 1 },
      { files: 1, bytes: 1 },
    ],
    0,
    measure,
  );
  assert.deepEqual(batches, [
    { start: 0, end: 1 },
    { start: 1, end: 2 },
    { start: 2, end: 3 },
  ]);
});

test('a resumed review continues at the saved count', () => {
  assert.deepEqual(intakeBatches(sized(70), 64, measure), [{ start: 64, end: 70 }]);
  assert.deepEqual(intakeBatches(sized(64), 64, measure), []);
});

test('a folder is one album when audio sits in it, a format folder or a disc folder', () => {
  assert.equal(albumRoot(['Album/01.flac']), true);
  assert.equal(albumRoot(['Album/FLAC/01.flac']), true);
  assert.equal(albumRoot(['Album/Disc 2/01.wav', 'Album/CD-1/01.wav']), true);
  assert.equal(albumRoot(['Shelf/Some Album/01.mp3']), false, 'a folder of albums');
  assert.equal(albumRoot(['Album/cover.jpg']), false);
});
