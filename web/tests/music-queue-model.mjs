// Personal queue persistence/isolation rules, independent of media decoding.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadSource } from './support/load-source.mjs';
import { randomUUID } from 'node:crypto';

test('personal queue isolation, ordering, storage limits and sign-out', async () => {
  const model = await loadSource('player/music-queue', { allow: ['react'] });
  const values = new Map();
  globalThis.localStorage = {
    getItem: (key) => values.get(key) || null,
    setItem: (key, value) => values.set(key, value),
  };
  const key = (user) => 'collector.music-queue.v1.' + user;
  const track = (title) => ({
    itemId: randomUUID(),
    collectionId: randomUUID(),
    album: 'An album',
    title,
    position: 1,
    representationId: randomUUID(),
    fileIndex: 0,
    mediaType: 'audio/flac',
  });
  const first = track('First'),
    second = track('Second');
  model.setMusicQueueUser('alice');
  model.addMusicTracks([first, second]);
  let alice = JSON.parse(values.get(key('alice')));
  const current = alice.current;
  model.reorderMusicTrack(current, 1);
  alice = JSON.parse(values.get(key('alice')));
  assert.equal(alice.current, current);
  assert.equal(alice.tracks[1].id, current, 'reorder changed the selected immutable track');
  model.setMusicQueueUser('bob');
  model.addMusicTracks([track('Bob only')]);
  assert.equal(
    JSON.parse(values.get(key('bob'))).tracks.length,
    1,
    'another user inherited the queue',
  );
  model.setMusicQueueUser('alice');
  model.removeMusicTrack(current);
  alice = JSON.parse(values.get(key('alice')));
  assert.equal(alice.tracks.length, 1);
  assert.equal(alice.tracks[0].title, 'Second');
  assert.equal(alice.current, alice.tracks[0].id);
  model.setMusicQueueUser();
  assert.equal(model.addMusicTracks([first]), 0, 'signed-out activity mutated a personal queue');
  assert.equal(JSON.parse(values.get(key('alice'))).tracks.length, 1);
  values.set(
    key('malformed'),
    JSON.stringify({
      tracks: [{ ...first, id: randomUUID(), representationId: '../../foreign' }],
      current: null,
    }),
  );
  model.setMusicQueueUser('malformed');
  model.addMusicTracks([second]);
  assert.equal(
    JSON.parse(values.get(key('malformed'))).tracks.length,
    1,
    'invalid stored coordinates were trusted',
  );
  assert.equal(model.addMusicTracks(Array.from({ length: 5700 }, () => first)), 4999);
  assert.equal(model.addMusicTracks([second]), 0);
  model.clearMusicQueue();
  assert.deepEqual(JSON.parse(values.get(key('malformed'))), { tracks: [], current: null });
  globalThis.localStorage.setItem = () => {
    throw new Error('Storage disabled');
  };
  assert.equal(model.addMusicTracks([first]), 1, 'storage failure prevented in-memory queue use');

  model.clearMusicQueue();
  assert.equal(model.startMusicTracks([first, second], true), true);
  assert.equal(model.addMusicTracks([]), 0);
  assert.equal(
    model.startMusicTracks(Array.from({ length: 5001 }, () => first)),
    false,
    'oversized playlist replaced the queue',
  );
  globalThis.localStorage.setItem = (k, v) => values.set(k, v);
  model.setMusicQueueUser('alice');
  assert.equal(model.startMusicTracks([first, second]), true);
  const played = JSON.parse(values.get(key('alice')));
  assert.equal(played.tracks[0].title, 'First');
  assert.equal(played.playRequest, played.current);
  model.setMusicQueueUser('bob');
  model.setMusicQueueUser('alice');
  model.addMusicTracks([]);
  assert.equal(
    JSON.parse(values.get(key('alice'))).playRequest,
    undefined,
    'reload restored autoplay',
  );

  // Play next goes straight after the current track and never replaces or reorders the rest.
  model.setMusicQueueUser('carol');
  model.clearMusicQueue();
  assert.equal(model.playNextMusicTracks([first]), 1, 'play next refused an empty queue');
  let carol = JSON.parse(values.get(key('carol')));
  assert.equal(carol.tracks.length, 1);
  assert.equal(
    carol.current,
    carol.tracks[0].id,
    'play next on an empty queue did not select the track',
  );
  assert.equal(carol.playRequest, undefined, 'play next started playback by itself');
  model.addMusicTracks([second, track('Third')]);
  carol = JSON.parse(values.get(key('carol')));
  model.selectMusicTrack(carol.tracks[1].id);
  model.playNextMusicTracks([track('Next A'), track('Next B')]);
  carol = JSON.parse(values.get(key('carol')));
  assert.deepEqual(
    carol.tracks.map((t) => t.title),
    ['First', 'Second', 'Next A', 'Next B', 'Third'],
    'play next did not insert after the current track in order',
  );
  assert.equal(carol.tracks[1].id, carol.current, 'play next changed the current track');
  model.playNextMusicTracks([track('Next C')]);
  carol = JSON.parse(values.get(key('carol')));
  assert.deepEqual(
    carol.tracks.map((t) => t.title),
    ['First', 'Second', 'Next A', 'Next B', 'Next C', 'Third'],
    'a second play next jumped ahead of the first pick',
  );
  model.selectMusicTrack(carol.tracks[2].id);
  model.playNextMusicTracks([track('After A')]);
  carol = JSON.parse(values.get(key('carol')));
  assert.deepEqual(
    carol.tracks.map((t) => t.title),
    ['First', 'Second', 'Next A', 'After A', 'Next B', 'Next C', 'Third'],
    'play next after the track changed did not go straight after the new current track',
  );
  model.selectMusicTrack(carol.tracks[6].id);
  model.playNextMusicTracks([track('Last')]);
  carol = JSON.parse(values.get(key('carol')));
  assert.equal(
    carol.tracks.at(-1).title,
    'Last',
    'play next after the final track was not appended',
  );
  model.clearMusicQueue();
  model.addMusicTracks(Array.from({ length: 4999 }, () => first));
  assert.equal(model.playNextMusicTracks([first, second]), 1, 'play next overfilled the queue');
  assert.equal(model.playNextMusicTracks([second]), 0);
  model.setMusicQueueUser();
  assert.equal(model.playNextMusicTracks([first]), 0, 'signed-out play next mutated a queue');
  console.log(
    'Music queue play next passed: empty queue, insertion after the current track, end of queue, full queue and sign-out.',
  );

  // What adding says: nothing added (a full queue) is an error, never a success;
  // some added says how many of how many; the limit comes from MAX_MUSIC_QUEUE.
  assert.equal(model.queuedMessage(12, 0).error, true, 'a full queue read as success');
  assert.equal(model.queuedMessage(1, 0, 'Song').error, true);
  const partial = model.queuedMessage(12, 5);
  assert.equal(partial.error, false);
  assert.match(partial.text, /\b5\b.*\b12\b/);
  assert.equal(model.queuedMessage(3, 3).error, false);
  assert.ok(model.queuedMessage(1, 0).text.includes(model.MAX_MUSIC_QUEUE.toLocaleString('en')));
  assert.ok(model.queueTooLong.includes(model.MAX_MUSIC_QUEUE.toLocaleString('en')));
  console.log(
    'Queue messages passed: a full queue is an error, partial adds say how many, and the limit is the constant.',
  );
});
