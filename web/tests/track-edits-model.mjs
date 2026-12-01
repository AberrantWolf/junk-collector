// Model tests for what "Edit tracks" saves: only the fields a person changed
// are written, earlier choices and unknown fields are kept, and the
// album-wide version choices pick and restore copies and formats.
import assert from 'node:assert/strict';
import test from 'node:test';
import { loadSource } from './support/load-source.mjs';

const edits = await loadSource('entry/track-edits');

const row = (source, position, more = {}) => ({
  source_representation_id: source,
  track_position: position,
  capture_id: 'c-' + source,
  title: `Track ${position}`,
  source_label: 'Folder ' + source,
  album_selection: 'included',
  state: { status: 'unavailable', reason: '' },
  can_prepare: false,
  frame_count: 0,
  start_frame: 0,
  ...more,
});

test('track edits preserve untouched and unknown fields and apply disc assignments', () => {
  // Untouched fields are not written.
  {
    const track = row('a', 3, { display_position: 3, disc_position: null });
    const opened = edits.trackForm(track, []);
    assert.deepEqual(opened, { title: 'Track 3', disc: '', number: '3', album: 'auto' });
    assert.equal(
      edits.formChange('a', 3, opened, { ...opened }),
      undefined,
      'an unchanged track is no change',
    );
    assert.equal(
      edits.formChange('a', 3, opened, { ...opened, title: ' Track 3 ' }),
      undefined,
      'spaces around a title are not a change',
    );
    assert.deepEqual(edits.formChange('a', 3, opened, { ...opened, title: 'New name' }), {
      source: 'a',
      position: 3,
      title: 'New name',
    });
    assert.deepEqual(
      edits.formChange('a', 3, opened, { ...opened, title: '  ' }),
      { source: 'a', position: 3, title: null },
      'an emptied title goes back to automatic',
    );
    assert.deepEqual(edits.formChange('a', 3, opened, { ...opened, disc: '2', number: '7' }), {
      source: 'a',
      position: 3,
      disc: 2,
      number: 7,
    });
    assert.deepEqual(edits.formChange('a', 3, opened, { ...opened, album: 'exclude' }), {
      source: 'a',
      position: 3,
      album: false,
    });
    const chosen = edits.trackForm(track, [
      { source_representation_id: 'a', track_position: 3, album_selected: true },
    ]);
    assert.equal(chosen.album, 'include', 'a saved version choice opens as chosen');
    assert.deepEqual(
      edits.formChange('a', 3, chosen, { ...chosen, album: 'auto' }),
      { source: 'a', position: 3, album: null },
      'Automatic clears a saved choice',
    );
  }

  // Number fields take whole numbers from 1 to 65535, or nothing.
  for (const ok of ['', '1', '  12 ', '65535']) assert.equal(edits.numberProblem(ok), false, ok);
  for (const bad of ['0', '-1', '1.5', 'abc', '65536', '1e3'])
    assert.equal(edits.numberProblem(bad), true, bad);

  // Applying changes keeps what it was not asked to change.
  {
    const existing = [
      {
        source_representation_id: 'a',
        track_position: 1,
        title: 'Mine',
        disc_position: 2,
        display_position: null,
        album_selected: null,
        future_field: 'kept',
      },
      {
        source_representation_id: 'b',
        track_position: 1,
        title: null,
        disc_position: null,
        display_position: null,
        album_selected: false,
      },
    ];
    const next = edits.applyTrackChanges(existing, [
      { source: 'a', position: 1, number: 4 },
      { source: 'c', position: 2, title: 'Fresh' },
    ]);
    assert.deepEqual(
      next.find((value) => value.source_representation_id === 'a'),
      {
        source_representation_id: 'a',
        track_position: 1,
        title: 'Mine',
        disc_position: 2,
        display_position: 4,
        album_selected: null,
        future_field: 'kept',
      },
      'other fields and unknown fields stay',
    );
    assert.deepEqual(
      next.find((value) => value.source_representation_id === 'b'),
      existing[1],
      'other tracks stay',
    );
    assert.deepEqual(
      next.find((value) => value.source_representation_id === 'c'),
      {
        source_representation_id: 'c',
        track_position: 2,
        title: 'Fresh',
        disc_position: null,
        display_position: null,
        album_selected: null,
      },
    );
    assert.deepEqual(
      existing[0].display_position,
      null,
      'the saved rows passed in are not changed in place',
    );
    const cleared = edits.applyTrackChanges(existing, [
      { source: 'b', position: 1, album: null },
      { source: 'a', position: 1, title: null, disc: null },
    ]);
    assert.equal(
      cleared.some((value) => value.source_representation_id === 'b'),
      false,
    );
    assert.equal(
      cleared.find((value) => value.source_representation_id === 'a').future_field,
      'kept',
    );
  }

  // Disc assignments keep other releases intact.
  {
    const release = 'r'.repeat(36),
      other = 'o'.repeat(36);
    const existing = [
      { source_representation_id: 'x', release_id: release, medium_position: 1 },
      { source_representation_id: 'y', release_id: release, medium_position: 2 },
      { source_representation_id: 'x', release_id: other, medium_position: 3 },
    ];
    const next = edits.applyDiscAssignments(existing, release, [
      { source: 'x', position: 2 },
      { source: 'y', position: null },
    ]);
    assert.deepEqual(next, [
      { source_representation_id: 'x', release_id: other, medium_position: 3 },
      { source_representation_id: 'x', release_id: release, medium_position: 2 },
    ]);
    assert.deepEqual(
      edits.applyDiscAssignments(undefined, release, [{ source: 'z', position: 1 }]),
      [{ source_representation_id: 'z', release_id: release, medium_position: 1 }],
    );
  }
});

test('album-wide format and copy choices compose consistently', () => {
  // Album-wide format choice.
  {
    const rows = [
      row('p', 1, { audio_format: { codec: 'wav', channels: 2, sample_rate: 44100 } }),
      row('p', 2, {
        audio_format: { codec: 'mp3', channels: 2, sample_rate: 44100 },
        album_selection: 'excluded',
      }),
      row('p', 1, { profile: { codec: 'flac' } }),
    ];
    const choices = edits.formatChoices(rows);
    assert.deepEqual(choices, [
      { source: 'p', label: 'Folder p', codecs: ['wav', 'mp3'], current: 'wav' },
    ]);
    assert.deepEqual(
      edits.formatChanges(rows, 'p', 'mp3'),
      [
        { source: 'p', position: 1, album: false },
        { source: 'p', position: 2, album: true },
      ],
      'extra formats are not originals and get no choice',
    );
    assert.deepEqual(edits.formatChanges(rows, 'p', ''), [
      { source: 'p', position: 1, album: null },
      { source: 'p', position: 2, album: null },
    ]);
    assert.deepEqual(
      edits.formatChoices(rows.map((value) => ({ ...value, album_selection: 'excluded' }))),
      [],
    );
  }

  // Album-wide copy choice.
  {
    const rows = [
      row('one', 1, { disc_position: 1 }),
      row('one', 2, { disc_position: 1 }),
      row('two', 1, { disc_position: 1, album_selection: 'excluded' }),
    ];
    const copies = edits.albumCopies(rows, (id) => id);
    assert.equal(copies.length, 2);
    assert.deepEqual(
      copies.map((copy) => [copy.key, copy.used]),
      [
        ['one', true],
        ['two', false],
      ],
    );
    assert.deepEqual(edits.copyChanges(rows, 'one'), [
      { source: 'two', position: 1, album: false },
    ]);
    assert.deepEqual(edits.copyChanges(rows, ''), [{ source: 'two', position: 1, album: null }]);
    assert.deepEqual(
      edits.albumCopies(
        [row('one', 1, { disc_position: 1 }), row('two', 1, { disc_position: 2 })],
        (id) => id,
      ),
      [],
    );
  }

  // "Plays from" and "Album uses" compose regardless of pick order.
  {
    const wav = { codec: 'wav', channels: 2, sample_rate: 44100 },
      mp3 = { codec: 'mp3', channels: 2, sample_rate: 44100 };
    const rows = [
      row('p', 1, { audio_format: wav }),
      row('p', 2, { audio_format: mp3 }),
      row('q', 1, { audio_format: wav }),
      row('q', 2, { audio_format: mp3 }),
    ];
    const opened = Object.fromEntries(
      rows.map((value) => [
        edits.versionKey(value.source_representation_id, value.track_position),
        'auto',
      ]),
    );
    const shown = (now) => {
      const formRows = edits.rowsAsForm(rows, opened, now);
      return {
        copy: edits.shownCopy(edits.albumCopies(formRows, (id) => id)),
        formats: edits.formatChoices(formRows),
      };
    };
    assert.equal(shown(opened).copy, '', 'both copies play before any pick');
    const expected = { 'p/1': 'exclude', 'p/2': 'include', 'q/1': 'exclude', 'q/2': 'exclude' };
    const formatFirst = edits.pickCopy(
      rows,
      opened,
      edits.pickFormat(rows, opened, 'p', 'mp3'),
      'p',
    );
    assert.deepEqual(formatFirst, expected);
    const copyFirst = edits.pickFormat(rows, edits.pickCopy(rows, opened, opened, 'p'), 'p', 'mp3');
    assert.deepEqual(copyFirst, expected);
    for (const now of [formatFirst, copyFirst]) {
      const view = shown(now);
      assert.equal(view.copy, 'p', 'Plays from shows the copy the form plays');
      assert.deepEqual(
        view.formats.map((choice) => [choice.source, choice.current]),
        [['p', 'mp3']],
        'Album uses shows the form’s format and hides the copy left out',
      );
    }
    const byHand = shown({ ...copyFirst, 'q/1': 'include' });
    assert.equal(byHand.copy, '', 'both copies now play, so Plays from no longer names one');
    const switched = edits.pickCopy(rows, opened, copyFirst, 'q');
    assert.equal(shown(switched).copy, 'q');
    assert.deepEqual([switched['p/1'], switched['p/2']], ['exclude', 'exclude']);
  }

  // A CD set and a purchase of the same album are two copies.
  {
    const rip = (source, disc) =>
      row(source, 1, { disc_position: disc, profile: { codec: 'flac' } });
    const copies = edits.albumCopies(
      [
        rip('cd1', 1),
        rip('cd2', 2),
        row('shop', 1, { disc_position: 1, album_selection: 'excluded' }),
        row('shop', 2, { disc_position: 2, album_selection: 'excluded' }),
      ],
      (id) => id,
    );
    assert.deepEqual(
      copies.map((copy) => [copy.key, copy.used]),
      [
        ['discs', true],
        ['shop', false],
      ],
    );
    assert.match(copies[0].label, /2 discs/);
  }
});
