// Model tests for the Identity tab: how a match lines up with the entry's
// own files (track counts, disc IDs, lengths), where the name in use came
// from, and which covers can be offered and deleted.
import assert from 'node:assert/strict';
import test from 'node:test';
import { loadSource } from './support/load-source.mjs';

const model = await loadSource('entry/identity-model');

const track = (position, length_ms = null) => ({ position, title: `Track ${position}`, length_ms });
const disc = (position, tracks, disc_ids = []) => ({ position, disc_ids, tracks });
const layout = (...discs) => ({ release_id: 'r', discs });
const source = (id, { disc = null, trackCount = null, discId = null } = {}) => ({
  id,
  label: `import ${id}`,
  disc,
  trackCount,
  discId,
});
const lengths = (entries) =>
  new Map(
    Object.entries(entries).map(([id, values]) => [
      id,
      new Map(values.map((ms, index) => [index + 1, ms])),
    ]),
  );

test('compareWithFiles aligns discs, track counts, disc IDs, and lengths', () => {
  // A one-disc release and one rip of it: counts, the disc ID and lengths agree.
  {
    const fit = model.compareWithFiles(
      layout(disc(1, [track(1, 180000), track(2, 200000)], ['ID-A'])),
      [source('a', { trackCount: 2, discId: 'ID-A' })],
      lengths({ a: [181000, 199500] }),
    );
    assert.equal(fit.agrees, true);
    assert.equal(fit.discs[0].discId, 'same');
    assert.equal(fit.discs[0].file.id, 'a');
    assert.deepEqual(
      fit.discs[0].tracks.map((row) => row.differs),
      [false, false],
      'a second or so apart is normal',
    );
    assert.match(fit.summary, /same number of tracks/i);
    assert.match(fit.summary, /disc ID matches/);
  }

  // A length more than the tolerance apart is pointed out; a missing length
  // on either side is never called a difference.
  {
    const fit = model.compareWithFiles(
      layout(disc(1, [track(1, 180000), track(2, null), track(3, 60000)])),
      [source('a', { trackCount: 3 })],
      lengths({ a: [180000 + model.LENGTH_TOLERANCE_MS + 1, 200000, null] }),
    );
    assert.deepEqual(
      fit.discs[0].tracks.map((row) => row.differs),
      [true, false, false],
    );
    assert.equal(fit.discs[0].discId, 'none_recorded', 'no ID recorded is not a mismatch');
    assert.equal(fit.agrees, false, 'a differing length is pointed out in the verdict');
    assert.match(fit.summary, /1 track length differs/);
  }

  // Different track counts, and a disc ID the release does not list.
  {
    const fit = model.compareWithFiles(
      layout(disc(1, [track(1), track(2), track(3)], ['ID-B'])),
      [source('a', { trackCount: 2, discId: 'ID-X' })],
      new Map(),
    );
    assert.equal(fit.agrees, false);
    assert.equal(fit.discs[0].discId, 'not_listed');
    assert.match(fit.summary, /number of tracks differs/);
    assert.match(fit.summary, /isn’t listed/);
  }

  // Two discs: imports line up by disc ID first, then by their disc number.
  {
    const two = layout(disc(1, [track(1)], ['ID-1']), disc(2, [track(1), track(2)], ['ID-2']));
    const fit = model.compareWithFiles(
      two,
      [
        source('second', { trackCount: 2, discId: 'ID-2', disc: 1 }),
        source('first', { trackCount: 1, disc: 1 }),
      ],
      new Map(),
    );
    assert.equal(fit.discs[0].file.id, 'first');
    assert.equal(fit.discs[1].file.id, 'second', 'the disc ID wins over a wrong disc number');
    assert.equal(fit.agrees, true);
  }

  // With one disc and one import left over, those two are paired; with more
  // left over nothing is guessed.
  {
    const two = layout(disc(1, [track(1)], ['ID-1']), disc(2, [track(1)]));
    const paired = model.compareWithFiles(
      two,
      [source('a', { discId: 'ID-1' }), source('b')],
      new Map(),
    );
    assert.equal(paired.discs[1].file.id, 'b');
    const unsure = model.compareWithFiles(
      layout(disc(1, [track(1)]), disc(2, [track(1)])),
      [source('a'), source('b')],
      new Map(),
    );
    assert.deepEqual(
      unsure.discs.map((value) => value.file),
      [null, null],
    );
    assert.equal(unsure.unplaced.length, 2);
    assert.equal(unsure.agrees, false);
    assert.match(unsure.summary, /2 of 2 discs have no import/);
  }

  // A second import of the same disc is counted, not hidden.
  {
    const fit = model.compareWithFiles(
      layout(disc(1, [track(1)], ['ID'])),
      [source('a', { discId: 'ID', trackCount: 1 }), source('b', { discId: 'ID', trackCount: 1 })],
      new Map(),
    );
    assert.equal(fit.discs[0].otherImports, 1);
    assert.equal(fit.unplaced.length, 0);
  }

  // An import with no recorded layout (a digital album) is counted by the
  // tracks found in it; with none found, the count stays unknown.
  {
    const one = layout(disc(1, [track(1), track(2), track(3)]));
    const counted = model.compareWithFiles(one, [source('a')], lengths({ a: [1000, 2000] }));
    assert.equal(counted.discs[0].file.trackCount, 2);
    assert.equal(counted.agrees, false, 'two tracks against three disagree');
    const unknown = model.compareWithFiles(one, [source('a')], new Map());
    assert.equal(unknown.discs[0].file.trackCount, null);
    assert.equal(unknown.agrees, false, 'an unknown count is not called a match');
    assert.match(unknown.summary, /isn’t known/);
    assert.doesNotMatch(unknown.summary, /differs|Same number/);
  }

  // An entry with no files gets no verdict, only the release's track list.
  {
    const fit = model.compareWithFiles(layout(disc(1, [track(1, 1000), track(2)])), [], new Map());
    assert.equal(fit.nothingToCompare, true);
    assert.equal(fit.summary, 'No files to compare yet.');
    assert.equal(fit.discs[0].tracks.length, 2);
    const some = model.compareWithFiles(
      layout(disc(1, [track(1)])),
      [source('a', { trackCount: 1 })],
      new Map(),
    );
    assert.equal(some.nothingToCompare, false);
  }
});

test('file lengths, sources, names, covers, match facts, and identity tools', () => {
  // Lengths come from decoded frames over the sample rate.
  {
    const rows = [
      {
        source_representation_id: 'a',
        track_position: 1,
        frame_count: 441000,
        audio_format: { sample_rate: 44100, channels: 2, codec: 'flac' },
      },
      {
        source_representation_id: 'a',
        track_position: 2,
        frame_count: 96000,
        audio_format: { sample_rate: 48000, channels: 2, codec: 'opus' },
      },
      { source_representation_id: 'b', track_position: 1, frame_count: 441000, audio_format: null },
      {
        source_representation_id: 'cd',
        track_position: 1,
        frame_count: 441000,
        profile: { codec: 'flac' },
        audio_format: null,
      },
    ];
    const found = model.fileLengths(rows);
    assert.equal(found.get('a').get(1), 10000);
    assert.equal(found.get('a').get(2), 2000);
    assert.equal(found.get('b').get(1), null);
    assert.equal(found.get('cd').get(1), 10000);
    const versions = model.fileLengths([
      {
        source_representation_id: 'c',
        track_position: 1,
        frame_count: 441000,
        profile: { codec: 'opus' },
        audio_format: { sample_rate: 48000, channels: 2, codec: 'opus' },
      },
      {
        source_representation_id: 'c',
        track_position: 1,
        frame_count: 441000,
        profile: null,
        audio_format: { sample_rate: 44100, channels: 2, codec: 'flac' },
      },
    ]);
    assert.equal(versions.get('c').get(1), 10000);
  }

  // The coverage answer becomes file sources; a disc number given by hand wins.
  {
    const sources = model.fileSources({
      media: [],
      sources: [
        {
          source_representation_id: 'a',
          file_label: 'Disc.cue',
          assigned_medium_position: 2,
          medium_position: 1,
          track_count: 5,
          recorded_disc_id: 'ID',
          capture_id: 'c',
          captured_at: '',
          file_count: 2,
          match_state: 'curator_assigned',
        },
      ],
    });
    assert.deepEqual(sources, [
      { id: 'a', label: 'Disc.cue', disc: 2, trackCount: 5, discId: 'ID' },
    ]);
    assert.deepEqual(model.fileSources(undefined), []);
  }

  assert.equal(model.formatLength(null), '—');
  assert.equal(model.formatLength(61499), '1:01');
  assert.equal(model.formatLength(3599500), '60:00');

  // Where the name came from.
  {
    const provider = (id) => (id === 'mb' ? 'MusicBrainz' : id);
    assert.equal(
      model.nameSource({ value: 'A', source: { source: 'manual' } }, true, provider),
      'Typed by you',
    );
    assert.equal(
      model.nameSource(
        {
          value: 'A',
          source: { source: 'candidate', identity: { provider: 'mb', provider_record_id: 'x' } },
        },
        true,
        provider,
      ),
      'From the match (MusicBrainz)',
    );
    assert.equal(
      model.nameSource({ value: 'A', source: { source: 'provisional' } }, true, provider),
      'From the imported files',
    );
    assert.equal(
      model.nameSource({ value: 'A', source: { source: 'provisional' } }, false, provider),
      'Typed when the entry was added',
    );
    assert.equal(model.nameSource(null, true, provider), 'Not set');
  }

  // Covers offered and delete guard.
  {
    const asset = (id, kind, archived = false) => ({ id, kind, archived, revision: 1 });
    const assets = [
      asset('c1', 'cover'),
      asset('c2', 'cover', true),
      asset('p1', 'photo'),
      asset('s1', 'scan'),
      asset('d1', 'document'),
    ];
    assert.deepEqual(
      model.coverChoices(assets, null, null).map((value) => value.id),
      ['c1'],
    );
    assert.deepEqual(
      model.coverChoices(assets, 's1', 'c1').map((value) => value.id),
      ['c1', 's1'],
    );
    assert.deepEqual(
      model.coverChoices(assets, 'd1', 'p1').map((value) => value.id),
      ['c1', 'p1'],
    );
    assert.ok(model.deleteBlocked({ id: 'c1' }, 'c1'), 'the chosen cover cannot be deleted');
    assert.equal(model.deleteBlocked({ id: 'c1' }, 's1'), undefined);
    assert.equal(model.deleteBlocked({ id: 'c1' }, null), undefined);
  }

  // Facts that tell matches apart.
  {
    const mb = model.matchFacts({
      identity: {
        provider: 'org.junk.providers.musicbrainz',
        provider_record_id: '11111111-2222-4333-8444-555555555555',
      },
      music_layout: {
        release_id: '11111111-2222-4333-8444-555555555555',
        release_kind: 'physical_cd',
        discs: [
          { position: 1, format: 'CD', disc_ids: [], tracks: [] },
          { position: 2, format: 'CD', disc_ids: [], tracks: [] },
        ],
      },
      details: {
        status: 'Official',
        disambiguation: 'Japanese edition',
        language: 'jpn',
        media: [{}, {}],
        private: 'x',
      },
    });
    assert.deepEqual(
      mb.map((f) => [f.label, f.value]),
      [
        ['MusicBrainz release', '11111111-2222-4333-8444-555555555555'],
        ['Status', 'Official'],
        ['Edition', 'Japanese edition'],
        ['Release format', 'Physical CD'],
        ['Language', 'jpn'],
        ['Discs', '2'],
      ],
    );
    assert.equal(
      model.isPseudoRelease({
        identity: {
          provider: 'org.junk.providers.musicbrainz',
          provider_record_id: '11111111-2222-4333-8444-555555555555',
        },
        details: { status: 'Pseudo-Release' },
      }),
      true,
    );
    assert.equal(
      model.isPseudoRelease({
        identity: {
          provider: 'org.junk.providers.musicbrainz',
          provider_record_id: '11111111-2222-4333-8444-555555555555',
        },
        details: { status: 'Official' },
      }),
      false,
    );
    assert.equal(
      model.musicReleaseFormatLabel({
        release_kind: 'digital_only',
        discs: [{ position: 1, format: 'Digital Media', disc_ids: [], tracks: [] }],
      }),
      'Digital-only',
    );
    assert.equal(
      model.musicReleaseFormatLabel({
        release_kind: 'physical_cd',
        discs: [{ position: 1, format: 'SHM-CD', disc_ids: [], tracks: [] }],
      }),
      'Physical CD (SHM-CD)',
    );
    assert.equal(model.digitalMatchFormatLabel([{ format: 'Digital Media' }]), 'Digital-only');
    assert.equal(model.digitalMatchFormatLabel([{ format: 'CD' }]), 'Physical CD');
    assert.equal(model.digitalMatchFormatLabel([{ format: '12" Vinyl' }]), '12" Vinyl');
    assert.equal(model.digitalMatchFormatLabel([{ format: null }]), undefined);
    assert.equal(
      mb[0].href,
      'https://musicbrainz.org/release/11111111-2222-4333-8444-555555555555',
    );
    const odd = model.matchFacts({
      identity: { provider: 'org.junk.providers.musicbrainz', provider_record_id: 'not-an-id' },
      details: null,
    });
    assert.equal(odd[0].href, undefined, 'only a real release ID becomes a link');
    const game = model.matchFacts({
      identity: { provider: 'org.junk.providers.local-dat', provider_record_id: 'dat:42' },
      details: {
        system: 'Sony - PlayStation',
        region: 'USA',
        serial: 'SLUS-00001',
        files: [{}, {}],
        label: 'x',
      },
    });
    assert.deepEqual(
      game.map((f) => f.label),
      ['System', 'Region', 'Serial', 'Files in the catalog row', 'Catalog record'],
    );
    assert.deepEqual(
      model.matchFacts({
        identity: { provider: 'org.junk.music.file-tags', provider_record_id: 'tags' },
        details: null,
      }),
      [],
      'imported tags have no facts to show',
    );
  }

  // Identity tools come from what the server sends with the review.
  {
    const provider = (id, availability) => ({
      id,
      availability,
      can_acquire: availability === 'available',
      guidance: '',
      label: id,
    });
    const review = ({ providers = [], systems = [], catalogs = false }) => ({
      providers,
      recognized_systems: systems,
      catalog_identification: catalogs,
    });
    const none = {
      onlineSearch: false,
      otherReleaseCovers: false,
      systemChoice: false,
      catalogIdentification: false,
    };
    assert.deepEqual(model.identityTools(undefined), none);
    assert.deepEqual(model.identityTools(review({})), none);
    assert.deepEqual(
      model.identityTools(
        review({
          providers: [
            provider(model.onlineSearchProvider, 'unconfigured'),
            provider(model.onlineCoverProvider, 'available'),
          ],
        }),
      ),
      { ...none, onlineSearch: true, otherReleaseCovers: true },
    );
    assert.deepEqual(
      model.identityTools(
        review({
          providers: [
            provider(model.onlineSearchProvider, 'inapplicable'),
            provider(model.onlineCoverProvider, 'inapplicable'),
          ],
          systems: [{ id: 'nes', name: 'NES' }],
          catalogs: true,
        }),
      ),
      { ...none, systemChoice: true, catalogIdentification: true },
    );
  }

  // A source is named by the server's label, never by its raw provider id.
  {
    const candidate = (provider, provider_label) => ({
      identity: { provider, provider_record_id: 'r' },
      provider_label,
    });
    assert.equal(
      model.sourceName(
        { provider_labels: { 'org.example.a': 'Source A' }, candidates: [] },
        'org.example.a',
      ),
      'Source A',
    );
    assert.equal(
      model.sourceName(
        { provider_labels: {}, candidates: [candidate('org.example.b', 'Source B')] },
        'org.example.b',
      ),
      'Source B',
    );
    assert.doesNotMatch(
      model.sourceName({ provider_labels: {}, candidates: [] }, 'org.example.c'),
      /org\.example/,
    );
  }
});
