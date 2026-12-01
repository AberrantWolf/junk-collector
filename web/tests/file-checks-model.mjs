// Model tests for the expert file checks: which checks an import offers and
// which one is chosen, worked out from the checks the server lists for the
// entry, never from the entry's type.
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import assert from 'node:assert/strict';
const sourceDir = fileURLToPath(new URL('../src/', import.meta.url));
const result = await build({
  entryPoints: [sourceDir + 'entry/file-checks.ts'],
  bundle: true,
  write: false,
  format: 'esm',
  platform: 'neutral',
});
const model = await import(
  'data:text/javascript;base64,' + Buffer.from(result.outputFiles[0].text).toString('base64')
);

const check = (id, state = 'available') => ({
  id,
  label: id,
  availability: state === 'available' ? { state } : { state, limitation: 'Not yet' },
});
const files = (...names) => names.map((name) => ({ name }));
const ids = (list) => list.map((value) => value.id);
const music = [
  check('org.junk.music.import-analysis'),
  check('org.junk.music.cd-structure'),
  check('org.junk.music.accuraterip-verification'),
  check('org.junk.music.catalog-verification', 'unavailable'),
];
const games = [
  check('org.junk.games.import-analysis'),
  check('org.junk.games.cd-audio'),
  check('org.junk.games.hash'),
  check('org.junk.games.inspect-ines'),
  check('org.junk.games.hash-tracks'),
  check('org.junk.games.catalog-verification'),
];
// A type this page knows no checks for, whatever its id says.
const unknown = [
  check('org.example.video.import-analysis'),
  check('org.example.video.catalog-verification'),
];

// An entry has checks here only when the server lists one this page can run.
{
  assert.equal(model.hasFileChecks(music), true);
  assert.equal(model.hasFileChecks(games), true);
  assert.equal(model.hasFileChecks(unknown), false);
  assert.equal(model.hasFileChecks([]), false);
}

// Digital audio analysis is offered only for loose audio files, never for a
// disc rip with a cue sheet; AccurateRip is run from the import's card.
{
  assert.deepEqual(ids(model.offeredChecks(music, files('01.flac', '02.flac'))), [
    'org.junk.music.import-analysis',
    'org.junk.music.cd-structure',
  ]);
  assert.deepEqual(ids(model.offeredChecks(music, files('disc.cue', 'disc.bin', '01.wav'))), [
    'org.junk.music.cd-structure',
  ]);
  assert.deepEqual(ids(model.offeredChecks(games, files('game.nes'))), [
    'org.junk.games.cd-audio',
    'org.junk.games.hash',
    'org.junk.games.inspect-ines',
    'org.junk.games.hash-tracks',
    'org.junk.games.catalog-verification',
  ]);
  assert.deepEqual(model.offeredChecks(unknown, files('a.flac')), []);
}

// The first check: a focused opening, then last time's choice while it is
// still offered, then the usual one, then the first that can run.
{
  assert.equal(
    model.firstCheck(music, files('01.flac'), 'files'),
    'org.junk.music.import-analysis',
  );
  assert.equal(
    model.firstCheck(music, files('disc.cue'), 'structure'),
    'org.junk.music.cd-structure',
  );
  assert.equal(
    model.firstCheck(games, files('disc.cue'), 'accuraterip'),
    'org.junk.games.cd-audio',
  );
  assert.equal(model.firstCheck(games, files('game.nes'), 'files'), '');
  assert.equal(
    model.firstCheck(games, files('game.nes'), undefined, 'org.junk.games.inspect-ines'),
    'org.junk.games.inspect-ines',
  );
  assert.equal(
    model.firstCheck(music, files('disc.cue'), undefined, 'org.junk.music.import-analysis'),
    'org.junk.music.cd-structure',
    'a saved choice no longer offered is not reused',
  );
  assert.equal(model.firstCheck(music, files('01.flac')), 'org.junk.music.import-analysis');
  assert.equal(model.firstCheck(music, files('disc.cue')), 'org.junk.music.cd-structure');
  assert.equal(model.firstCheck(games, files('game.nes')), 'org.junk.games.hash');
  assert.equal(
    model.firstCheck(
      [check('org.junk.games.inspect-ines', 'unavailable'), check('org.junk.games.hash-tracks')],
      files('a.bin'),
    ),
    'org.junk.games.hash-tracks',
  );
  assert.equal(model.firstCheck(unknown, files('a.flac')), '');
}

// Catalog snapshots are loaded only for the catalogs the entry's checks use.
{
  assert.deepEqual(model.catalogSnapshotProviders(music), ['org.junk.providers.accuraterip']);
  assert.deepEqual(model.catalogSnapshotProviders(games), ['org.junk.providers.local-dat']);
  assert.deepEqual(model.catalogSnapshotProviders(unknown), []);
}

console.log('file checks model checks passed');
