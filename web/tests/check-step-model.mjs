// Model tests for the Add page's check step: which folders need a decision,
// which carry a note, which are ready, and when an extra-format warning is
// worth showing. The number of folders must never change the answer.
import assert from 'node:assert/strict';
import test from 'node:test';
import { loadSource } from './support/load-source.mjs';

const model = await loadSource('imports/add-model.tsx', { allow: ['runtime', 'react', 'tsx'] });

const file = (name, bytes = 10) => ({ name, bytes, sha256: null });
const folder = (name, files, extra = {}) => ({
  package: {
    source: { kind: 'inbox', label: 'Drop', package_name: name },
    files,
    anchor_file_index: null,
    ...extra.package,
  },
  destination: extra.destination ?? { destination: 'separate' },
  ...extra.top,
});
const plan = (files, extra = {}) => ({
  position: 0,
  source: { kind: 'inbox', label: 'Drop', package_name: 'x' },
  files,
  default_title: 'x',
  anchors: [],
  blockers: [],
  analysis_available: true,
  metadata_available: true,
  artwork_available: true,
  preparation_available: false,
  preparation_reason: null,
  music_actions_available: true,
  ...extra,
});
const flacFiles = [file('01.flac'), file('02.flac')];
const tracks = (names) => names.map((file_name) => ({ file_name }));
const layout = (names, needs = false) => ({
  tracks: tracks(names),
  needs_attention: needs,
  notices: [],
});
const ready = () => [
  folder('Album', flacFiles),
  plan(flacFiles, { music_layout: layout(['01.flac', '02.flac']) }),
];

test('checkSummary and checkFolder classify ready, decided, noted, and blocked folders', () => {
  // The defect: with ten or fewer folders, every folder was said to need a
  // decision. Ready folders are ready at any count.
  for (const count of [1, 2, 10, 11, 40]) {
    const pairs = Array.from({ length: count }, ready);
    const summary = model.checkSummary(
      pairs.map((p) => p[0]),
      pairs.map((p) => p[1]),
    );
    assert.equal(summary.decide.length, 0, `${count} ready folders need no decision`);
    assert.equal(summary.ready.length, count);
    assert.equal(summary.blocked, false);
    assert.equal(summary.files, count * 2);
    assert.equal(summary.bytes, count * 20);
  }

  // Playback that the server could not settle needs a person, and Start waits.
  {
    const [entry] = ready();
    const check = model.checkFolder(
      entry,
      plan(flacFiles, { music_layout: layout(['01.flac'], true) }),
    );
    assert.ok(check.decision);
    assert.equal(check.blocksStart, true);
    // Once the person chooses the tracks, the folder is ready.
    const chosen = { ...entry, package: { ...entry.package, album_tracks: tracks(['01.flac']) } };
    assert.equal(
      model.checkFolder(chosen, plan(flacFiles, { music_layout: layout(['01.flac'], true) }))
        .decision,
      undefined,
    );
    // Choosing nothing to play is not a choice the import can use.
    const none = { ...entry, package: { ...entry.package, album_tracks: [] } };
    assert.equal(model.checkFolder(none, plan(flacFiles)).blocksStart, true);
  }

  // A folder added to an album or another entry needs a copy label unless it is
  // a digital purchase that already has one.
  {
    const files = [file('disc.cue'), file('disc.bin')];
    const unlabeled = folder('Disc', files, {
      destination: { destination: 'existing', item_id: 'i1', expected_revision: 1, copy_key: ' ' },
    });
    assert.equal(model.checkFolder(unlabeled, plan(files)).blocksStart, true);
    const labeled = folder('Disc', files, {
      destination: {
        destination: 'existing',
        item_id: 'i1',
        expected_revision: 1,
        copy_key: 'Copy 1',
      },
    });
    assert.equal(model.checkFolder(labeled, plan(files)).decision, undefined);
  }

  // Several .cue/.toc files ask which one describes the disc, but the files are
  // saved either way, so Start is not held.
  {
    const files = [file('a.cue'), file('b.cue'), file('a.bin')];
    const check = model.checkFolder(
      folder('CD', files),
      plan(files, {
        anchors: [
          { file_index: 0, label: 'CUE', selected: false },
          { file_index: 1, label: 'CUE', selected: false },
        ],
        blockers: [
          {
            kind: 'ambiguous_anchors',
            message: 'server words',
            blocks_analysis: true,
            blocks_preservation: false,
          },
        ],
      }),
    );
    assert.ok(check.decision);
    assert.equal(check.blocksStart, false);
  }

  // A folder with no audio is a note, not a decision: there is nothing to choose.
  {
    const files = [file('readme.txt')];
    const message = 'No audio found in this folder (1 text file). The files can still be saved.';
    const p = plan(files, {
      blockers: [
        { kind: 'unsupported_package', message, blocks_analysis: true, blocks_preservation: false },
      ],
    });
    const check = model.checkFolder(folder('Not Music', files), p);
    assert.equal(check.decision, undefined);
    assert.equal(check.note, message);
    assert.equal(check.blocksStart, false);
    const [entry, good] = ready();
    const summary = model.checkSummary([entry, folder('Not Music', files)], [good, p]);
    assert.deepEqual(summary.noted, [1]);
    assert.deepEqual(summary.ready, [0]);
    assert.deepEqual(summary.decide, []);
  }

  // A folder whose plan has not arrived yet is not called a problem.
  assert.deepEqual(model.checkFolder(folder('Later', flacFiles), undefined), {
    blocksStart: false,
  });
});

test('folder facts, FLAC outcomes, and stable folder keys', () => {
  // One line per folder: what plays and what was left out.
  {
    const files = [file('WAV/01.wav'), file('WAV/02.wav'), file('MP3/01.mp3')];
    const entry = folder('Mixed', files);
    const facts = model.folderFacts(
      entry,
      plan(files, { music_layout: layout(['WAV/01.wav', 'WAV/02.wav']) }),
    );
    assert.match(facts, /^2 tracks/);
    assert.match(facts, /WAV/);
    assert.match(facts, /MP3 left out/);
    assert.equal(
      model.folderFacts(folder('Docs', [file('a.txt')]), plan([file('a.txt')])),
      '1 file',
    );
    assert.equal(
      model.folderDestination(entry),
      '',
      'a new entry is the usual case and is not repeated on every row',
    );
    assert.match(
      model.folderDestination({
        ...entry,
        destination: { destination: 'existing', item_id: 'i', expected_revision: 1, copy_key: 'x' },
        destinationItem: { id: 'i', title: 'Harbour Lights' },
      }),
      /Harbour Lights/,
    );
  }

  // What choosing FLAC will do, only once FLAC is chosen. Folders that cannot
  // get a copy (or need none) are named, not counted as failures; the import
  // still goes ahead for them without a copy.
  {
    const can = plan(flacFiles, { preparation_available: true, default_title: 'Can' });
    const cannot = plan(flacFiles, {
      preparation_available: false,
      default_title: 'CD',
      preparation_reason:
        'Choose which file describes the CD (its .cue or .toc) before making a FLAC copy.',
    });
    const playsAsIs = plan(flacFiles, { default_title: 'Already FLAC' });
    for (const choice of ['default', 'none', '128'])
      assert.equal(
        model.flacOutcome(choice, [cannot, playsAsIs]),
        undefined,
        `${choice} asks for no FLAC`,
      );
    assert.equal(
      model.flacOutcome('flac', [can, can]),
      undefined,
      'nothing to say when every folder gets a copy',
    );
    const outcome = model.flacOutcome('flac', [can, cannot, playsAsIs, cannot]);
    assert.equal(outcome.copies, 1);
    assert.equal(outcome.total, 4);
    assert.deepEqual(outcome.without, ['CD', 'Already FLAC', 'CD']);
    assert.equal(outcome.reasons.length, 1, 'the same reason is said once');
    assert.equal(
      outcome.unexplained,
      1,
      'a folder with no reason of its own is counted so the bar can say why',
    );
    assert.equal(model.flacOutcome('flac', []), undefined);
    assert.equal(outcome.noEncoder, false);
    // No FLAC encoder on this server: no folder gets one, and that is why.
    const none = model.flacOutcome(
      'flac',
      [playsAsIs, playsAsIs],
      'FLAC encoder is not configured',
    );
    assert.equal(none.noEncoder, true);
    assert.equal(none.copies, 0);
    assert.equal(none.unexplained, 0, 'no folder is left to "need none"');
    assert.equal(
      model.flacOutcome('128', [playsAsIs], 'FLAC encoder is not configured'),
      undefined,
      'only said when FLAC is chosen',
    );
  }

  // A folder is known by an id of its own for the length of a check, not by its
  // place in the list or its name: two dropped folders named "Live" (from
  // A/Live and B/Live) must not share what was opened or decided.
  {
    const a = folder('Live', [file('A/Live/disc.cue')]),
      b = folder('Live', [file('B/Live/disc.cue')]);
    const [first, second] = model.withFolderIds([a, b]);
    assert.notEqual(
      model.folderKey(first),
      model.folderKey(second),
      'same-named folders get different keys',
    );
    assert.equal(
      model.folderKey(first),
      model.folderKey({ ...first, destination: { destination: 'separate' } }),
      'a folder keeps its key as it changes',
    );
    const again = model.withFolderIds([second, first]);
    assert.equal(
      model.folderKey(again[0]),
      model.folderKey(second),
      'ids already given are kept when the list moves',
    );
    const [x, y] = model.withFolderIds([first, { ...first }]);
    assert.notEqual(
      model.folderKey(x),
      model.folderKey(y),
      'a copied id is replaced, never shared',
    );
    // A draft saved before ids existed still tells the two apart.
    assert.notEqual(model.folderKey(a), model.folderKey(b));
  }
});
