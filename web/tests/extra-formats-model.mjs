// Model tests for an entry's extra-format lines on the Files tab: what each
// line counts, and when it offers Finish, Remove, Stop and Retry.
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import assert from 'node:assert/strict';
const source = fileURLToPath(new URL('../src/', import.meta.url));
// audio-profiles imports React through the shared runtime; the model uses
// none of it, so the runtime is an empty stand-in here.
const runtime = {
  name: 'runtime',
  setup(b) {
    b.onResolve({ filter: /^@collector\/runtime$/ }, () => ({
      path: 'runtime',
      namespace: 'stub',
    }));
    b.onLoad({ filter: /.*/, namespace: 'stub' }, () => ({
      contents: 'export default {};',
      loader: 'js',
    }));
  },
};
const result = await build({
  entryPoints: [source + 'entry/extra-formats-model.ts'],
  bundle: true,
  write: false,
  format: 'esm',
  platform: 'neutral',
  plugins: [runtime],
});
const model = await import(
  'data:text/javascript;base64,' + Buffer.from(result.outputFiles[0].text).toString('base64')
);

const flac = { codec: 'flac' };
const opus = { codec: 'opus', bitrate_kbps: 128 };
const src = (id, more = {}) => ({
  capture_id: 'c-' + id,
  source_representation_id: id,
  track_count: 10,
  already_available: 0,
  preparing: 0,
  eligible: 10,
  default_selected: true,
  unavailable: [],
  ...more,
});
const plan = (discs, more = {}) => ({
  item_id: 'i',
  profile: flac,
  blockers: [],
  can_submit: true,
  maximum_members: 256,
  total_tracks: 10,
  discs,
  ...more,
});
const disc = (capture, sources, ambiguous = false) => ({
  capture_id: capture,
  sources,
  ambiguous,
  message: ambiguous ? 'Choose which source to use for this disc.' : null,
});
const summary = (profile, more = {}) => ({
  profile,
  tracks: 10,
  bytes: 1000,
  requested_by: [],
  unknown_origin: false,
  captures: [{ capture_id: 'c-a', revision: 3 }],
  ...more,
});
const batch = (profile, more = {}) => ({
  batch_id: 'b',
  item_id: 'i',
  profile,
  created_at: '2026-01-01T00:00:00Z',
  updated_at: '',
  admission_state: 'completed',
  can_cancel: false,
  can_retry: false,
  cancelled: 0,
  cancelled_by_user: false,
  failed: 0,
  ineligible: 0,
  queued: 0,
  running: 0,
  succeeded: 0,
  members: [],
  ...more,
});

// A complete format: counted from the plan, removable, nothing to finish.
{
  const line = model.formatLine(
    flac,
    summary(flac),
    plan([disc('c-a', [src('a', { already_available: 10, eligible: 0 })])]),
    undefined,
    {},
  );
  assert.equal(line.made, 10);
  assert.equal(line.total, 10);
  assert.equal(line.bytes, 1000);
  assert.equal(line.canFinish, false);
  assert.equal(line.canRemove, true);
  assert.equal(line.making, null);
}
// A partly made format offers Finish for the tracks that can still be made.
{
  const line = model.formatLine(
    opus,
    summary(opus, { tracks: 4 }),
    plan([disc('c-a', [src('a', { already_available: 4, eligible: 6 })])]),
    undefined,
    {},
  );
  assert.deepEqual([line.made, line.total, line.missing, line.canFinish], [4, 10, 6, true]);
}
// Tracks that can't be made (no encoder, for example) never offer Finish,
// and a plan the server refuses never offers it either.
{
  assert.equal(
    model.formatLine(
      flac,
      summary(flac),
      plan([disc('c-a', [src('a', { already_available: 4, eligible: 0 })])]),
      undefined,
      {},
    ).canFinish,
    false,
  );
  assert.equal(
    model.formatLine(
      flac,
      summary(flac),
      plan([disc('c-a', [src('a', { eligible: 6 })])], { can_submit: false }),
      undefined,
      {},
    ).canFinish,
    false,
  );
}
// Without a plan no counts are claimed.
{
  const line = model.formatLine(flac, summary(flac), undefined, undefined, {});
  assert.equal(line.made, null);
  assert.equal(line.total, null);
  assert.equal(line.canFinish, false);
}
// Work in flight: progress, Stop when the server allows it, no Finish.
{
  const running = batch(flac, {
    running: 2,
    queued: 5,
    succeeded: 3,
    can_cancel: true,
    members: Array.from({ length: 10 }, (_, i) => ({
      member_id: String(i),
      state: i < 3 ? 'succeeded' : 'queued',
    })),
  });
  const line = model.formatLine(
    flac,
    undefined,
    plan([disc('c-a', [src('a', { preparing: 7, already_available: 3, eligible: 0 })])]),
    running,
    {},
  );
  assert.deepEqual(line.making, { done: 3, of: 10 });
  assert.equal(line.canCancel, true);
  assert.equal(line.canFinish, false);
  assert.equal(line.canRemove, false, 'nothing saved yet, so nothing to remove');
}
// A batch the server hasn't planned yet still counts as at work.
{
  const pending = batch(flac, { admission_state: 'queued' });
  assert.equal(model.activeBatch(pending), true);
  assert.deepEqual(
    model.formatLine(flac, undefined, plan([disc('c-a', [src('a')])]), pending, {}).making,
    { done: 0, of: 10 },
  );
}
// A finished batch with failures offers Retry and says how many failed.
{
  const done = batch(flac, { failed: 2, succeeded: 8, can_retry: true });
  const line = model.formatLine(
    flac,
    summary(flac),
    plan([disc('c-a', [src('a', { already_available: 8, eligible: 2 })])]),
    done,
    {},
  );
  assert.equal(line.failed, 2);
  assert.equal(line.canRetry, true);
  assert.equal(line.making, null);
}
// A disc with two sets of originals and no choice is undecided: it is not
// counted and nothing is made for it until a person picks one.
{
  const two = plan([
    disc(
      'c-a',
      [
        src('a', { default_selected: false }),
        src('b', { default_selected: false, track_count: 12 }),
      ],
      true,
    ),
  ]);
  assert.equal(model.chosenSources(two, {}).undecided.length, 1);
  assert.equal(model.formatLine(flac, undefined, two, undefined, {}).total, 0);
  assert.deepEqual(model.chosenSources(two, { 'c-a': 'b' }), { sources: ['b'], undecided: [] });
  assert.equal(model.formatLine(flac, undefined, two, undefined, { 'c-a': 'b' }).total, 12);
  // A stale choice (a source no longer listed) falls back to asking.
  assert.equal(model.chosenSources(two, { 'c-a': 'gone' }).undecided.length, 1);
}
// The newest batch per format wins.
{
  const latest = model.latestBatches([
    batch(flac, { batch_id: 'old', created_at: '2026-01-01T00:00:00Z' }),
    batch(flac, { batch_id: 'new', created_at: '2026-02-01T00:00:00Z' }),
    batch(opus, { batch_id: 'o' }),
  ]);
  assert.equal(latest.get('flac').batch_id, 'new');
  assert.equal(latest.get('opus:128').batch_id, 'o');
}
// Add offers only formats not saved yet.
{
  const choices = model.addChoices(new Set(['flac', 'opus:128'])).map((choice) => choice.preset);
  assert.ok(!choices.includes('flac') && !choices.includes('128'));
  assert.ok(choices.includes('96'));
}
// FLAC for an album whose originals are FLAC: nothing to add.
{
  assert.equal(
    model.addable(plan([disc('c-a', [src('a', { already_available: 10, eligible: 0 })])]), {}),
    0,
  );
  assert.equal(model.addable(plan([disc('c-a', [src('a', { eligible: 7 })])]), {}), 7);
}
// Tracks a person stopped can be made again.
{
  const stopped = model.formatLine(
    flac,
    undefined,
    plan([disc('c-a', [src('a', { eligible: 4 })])]),
    batch(flac, { cancelled: 4, can_retry: true }),
    {},
  );
  assert.equal(stopped.stopped, 4);
  assert.equal(stopped.canRetry, true);
}
// A format whose only batch was stopped still gets a line, so Retry is reachable.
{
  assert.deepEqual(model.batchFormats([batch(opus, { cancelled: 3, can_retry: true })]), [opus]);
  assert.deepEqual(
    model.batchFormats([batch(opus, { succeeded: 3 })]),
    [],
    'finished work alone adds no line',
  );
  assert.equal(
    model.lineShown(
      model.formatLine(
        opus,
        undefined,
        plan([disc('c-a', [src('a', { eligible: 3 })])]),
        batch(opus, { cancelled: 3, can_retry: true }),
        {},
      ),
    ),
    true,
  );
}
// A partly made format says why its remaining tracks can't be made, using
// the server's reason, and only for the originals chosen.
{
  const why = 'a 32-bit float WAV can’t be saved as FLAC without changing it';
  const line = model.formatLine(
    flac,
    summary(flac, { tracks: 8 }),
    plan([
      disc('c-a', [
        src('a', {
          already_available: 8,
          eligible: 0,
          unavailable: [{ reason: why, track_positions: [9, 10] }],
        }),
      ]),
    ]),
    undefined,
    {},
  );
  assert.deepEqual([line.made, line.total, line.missing, line.canFinish], [8, 10, 0, false]);
  assert.deepEqual(line.unavailable, [{ reason: why, tracks: [9, 10] }]);
  const two = plan([
    disc(
      'c-a',
      [
        src('a', { unavailable: [{ reason: why, track_positions: [1] }] }),
        src('b', {
          default_selected: false,
          unavailable: [{ reason: 'other', track_positions: [2] }],
        }),
      ],
      true,
    ),
  ]);
  assert.deepEqual(model.formatLine(flac, undefined, two, undefined, { 'c-a': 'b' }).unavailable, [
    { reason: 'other', tracks: [2] },
  ]);
}
// A batch that failed before planning any track keeps its line, says why
// and offers Retry.
{
  const refused = batch(flac, {
    admission_state: 'failed',
    admission_error: 'No FLAC encoder is installed.',
    can_retry: true,
  });
  assert.equal(model.batchFormats([refused]).length, 1);
  const line = model.formatLine(flac, undefined, plan([disc('c-a', [src('a')])]), refused, {});
  assert.equal(line.admissionError, 'No FLAC encoder is installed.');
  assert.equal(line.canRetry, true);
  assert.equal(model.lineShown(line), true);
}
console.log('extra formats model ok');
