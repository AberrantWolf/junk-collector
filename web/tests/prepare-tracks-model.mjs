import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadSource } from './support/load-source.mjs';

const model = await loadSource('player/prepare-tracks');

const track = (id, overrides = {}) => ({
  id,
  itemId: '00000000-0000-0000-0000-000000000001',
  collectionId: '00000000-0000-0000-0000-000000000002',
  album: 'Test Album',
  title: `Track ${id}`,
  position: 1,
  representationId: '00000000-0000-0000-0000-000000000010',
  fileIndex: 0,
  mediaType: 'audio/wav',
  ...overrides,
});

test('original mode and empty/tail positions never request preparation', () => {
  const tracks = [track('1'), track('2', { fileIndex: 1 })];
  assert.equal(model.selectTracksToPrepare(tracks, '1', 'original', 128), null);
  assert.equal(model.selectTracksToPrepare(tracks, null, 'high_bandwidth', 128), null);
  assert.equal(model.selectTracksToPrepare(tracks, 'missing', 'high_bandwidth', 128), null);
  assert.equal(model.selectTracksToPrepare(tracks, '2', 'high_bandwidth', 128), null);
});

test('high_bandwidth skips native FLAC/MP3 originals while low_bandwidth includes them', () => {
  const tracks = [
    track('1'),
    track('2', { mediaType: 'audio/flac', fileIndex: 1 }),
    track('3', { mediaType: 'audio/mpeg', fileIndex: 2 }),
    track('4', {
      liveOnly: true,
      sourceId: '00000000-0000-0000-0000-000000000020',
      sourcePosition: 4,
      mediaType: 'audio/flac',
    }),
    track('5', { mediaType: 'audio/wav', fileIndex: 4 }),
  ];

  const hi = model.selectTracksToPrepare(tracks, '1', 'high_bandwidth', 128);
  assert.deepEqual(hi, {
    mode: 'high_bandwidth',
    tracks: [
      {
        item_id: '00000000-0000-0000-0000-000000000001',
        source_id: '00000000-0000-0000-0000-000000000020',
        track: 4,
      },
      {
        item_id: '00000000-0000-0000-0000-000000000001',
        source_id: '00000000-0000-0000-0000-000000000010',
        file: 4,
      },
    ],
  });

  const lo = model.selectTracksToPrepare(tracks, '1', 'low_bandwidth', 96);
  assert.equal(lo.mode, 'low_bandwidth');
  assert.equal(lo.bitrate, 96);
  assert.equal(lo.tracks.length, 4);
  assert.deepEqual(lo.tracks[0], {
    item_id: '00000000-0000-0000-0000-000000000001',
    source_id: '00000000-0000-0000-0000-000000000010',
    file: 1,
  });
});

test('deduplicates repeated upcoming tracks and caps at lookahead limit', () => {
  const tracks = [track('0')];
  for (let i = 1; i <= 30; i++) {
    tracks.push(
      track(`t${i}`, {
        sourceId: '00000000-0000-0000-0000-000000000030',
        sourcePosition: i <= 3 ? 1 : i,
      }),
    );
  }
  const req = model.selectTracksToPrepare(tracks, '0', 'high_bandwidth', 128);
  assert.equal(req.tracks.length, 20);
  assert.equal(req.tracks[0].track, 1);
  assert.equal(req.tracks[1].track, 4);
});

test('requestPrepareTracks posts once, returns success status, and swallows errors cleanly', async () => {
  const calls = [];
  const req = {
    mode: 'low_bandwidth',
    bitrate: 128,
    tracks: [
      {
        item_id: '00000000-0000-0000-0000-000000000001',
        source_id: '00000000-0000-0000-0000-000000000010',
        track: 2,
      },
    ],
  };
  const failed = await model.requestPrepareTracks(async (path, init) => {
    calls.push({ path, method: init.method, body: JSON.parse(init.body) });
    throw new Error('offline');
  }, req);
  assert.equal(failed, false);
  assert.equal(calls.length, 1);
  assert.equal(calls[0].path, '/music/prepare');
  assert.equal(calls[0].method, 'POST');
  assert.deepEqual(calls[0].body, req);

  const succeeded = await model.requestPrepareTracks(
    async () => ({ accepted: 1, skipped: 0 }),
    req,
  );
  assert.equal(succeeded, true);

  const abortedController = new AbortController();
  abortedController.abort();
  let abortedCalled = false;
  const aborted = await model.requestPrepareTracks(
    async () => {
      abortedCalled = true;
      return { accepted: 0, skipped: 0 };
    },
    req,
    abortedController.signal,
  );
  assert.equal(aborted, false);
  assert.equal(abortedCalled, false);
});
