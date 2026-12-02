// Model tests for the album grouping screen: disambiguating identical-title
// discs, building and sorting the disc layout preview, detecting duplicate or
// unassigned discs, and gating physical copy combination.
import assert from 'node:assert/strict';
import test from 'node:test';
import { loadSource } from './support/load-source.mjs';

const model = await loadSource('review/album-grouping-model');

function makeItem(
  id,
  {
    title = 'Balance and Ruin',
    subtitle = 'OC ReMix',
    folder,
    inventoryTitle,
    candidateId = 'rel-1',
    artwork = 'art-1',
    components = [],
  } = {},
) {
  return {
    id,
    title,
    subtitle,
    inventory_title: inventoryTitle ?? null,
    supports_listening: true,
    primary_artwork: artwork,
    effective_metadata: {
      candidate: candidateId
        ? {
            provider: 'org.junk.providers.musicbrainz',
            provider_record_id: candidateId,
            provider_record_version: 'v1',
          }
        : null,
      resolution: 'automatic',
      title: { value: title, source: 'provider' },
    },
    captures: folder
      ? [{ id: `cap-${id}`, origin: { kind: 'server_folder', folder }, representations: [] }]
      : [],
    specimens: [
      {
        id: `spec-${id}`,
        label: 'Imported copy',
        components,
      },
    ],
  };
}

function makeCoverage(
  sources,
  media = [
    { position: 1, track_count: 17, registered_disc_ids: [] },
    { position: 2, track_count: 17, registered_disc_ids: [] },
    { position: 3, track_count: 16, registered_disc_ids: [] },
    { position: 4, track_count: 10, registered_disc_ids: [] },
  ],
) {
  return {
    release_id: 'rel-1',
    release_title: 'Balance and Ruin',
    media,
    sources,
  };
}

test('entryLabel disambiguates identical album titles using disc numbers and folder names', () => {
  const items = [
    makeItem('d4', { folder: 'ff6-balance-4' }),
    makeItem('d1', { folder: 'ff6-balance-1' }),
    makeItem('d3', { folder: 'ff6-balance-3' }),
  ];
  const coverages = {
    d4: makeCoverage([
      {
        capture_id: 'cap-d4',
        source_representation_id: 'rep-4',
        file_label: 'disc.toc',
        file_count: 5,
        track_count: 10,
        medium_position: 4,
        assigned_medium_position: null,
        match_state: 'disc_id_matched',
      },
    ]),
    d1: makeCoverage([
      {
        capture_id: 'cap-d1',
        source_representation_id: 'rep-1',
        file_label: 'disc.toc',
        file_count: 5,
        track_count: 17,
        medium_position: 1,
        assigned_medium_position: null,
        match_state: 'disc_id_matched',
      },
    ]),
    d3: makeCoverage([
      {
        capture_id: 'cap-d3',
        source_representation_id: 'rep-3',
        file_label: 'disc.toc',
        file_count: 5,
        track_count: 16,
        medium_position: 3,
        assigned_medium_position: null,
        match_state: 'disc_id_matched',
      },
    ]),
  };

  assert.equal(
    model.entryDetailLine(items[0], coverages.d4),
    'Disc 4 of 4 · 10 tracks · ff6-balance-4',
  );
  assert.equal(
    model.entryLabel(items, 0, coverages),
    'Balance and Ruin · OC ReMix (Disc 4 of 4 · 10 tracks · ff6-balance-4)',
  );
  assert.equal(
    model.entryLabel(items, 1, coverages),
    'Balance and Ruin · OC ReMix (Disc 1 of 4 · 17 tracks · ff6-balance-1)',
  );
  assert.equal(
    model.entryLabel(items, 2, coverages),
    'Balance and Ruin · OC ReMix (Disc 3 of 4 · 16 tracks · ff6-balance-3)',
  );
});

test('buildGroupingDiscSummary sorts preview in disc order and flags duplicates and unassigned discs', () => {
  const items = [
    makeItem('d4', { folder: 'ff6-balance-4' }),
    makeItem('d1', { folder: 'ff6-balance-1' }),
    makeItem('dx', { folder: 'ff6-balance-unknown' }),
  ];
  const coverages = {
    d4: makeCoverage([
      {
        capture_id: 'cap-d4',
        source_representation_id: 'rep-4',
        file_label: 'disc.toc',
        file_count: 5,
        track_count: 10,
        medium_position: 4,
        assigned_medium_position: null,
        match_state: 'disc_id_matched',
      },
    ]),
    d1: makeCoverage([
      {
        capture_id: 'cap-d1',
        source_representation_id: 'rep-1',
        file_label: 'disc.toc',
        file_count: 5,
        track_count: 17,
        medium_position: 1,
        assigned_medium_position: null,
        match_state: 'disc_id_matched',
      },
    ]),
    dx: makeCoverage([
      {
        capture_id: 'cap-dx',
        source_representation_id: 'rep-x',
        file_label: 'disc.toc',
        file_count: 5,
        track_count: 16,
        medium_position: null,
        assigned_medium_position: null,
        match_state: 'needs_assignment',
      },
    ]),
  };

  const before = model.buildGroupingDiscSummary(items, 'd4', coverages, {});
  assert.deepEqual(
    before.previewRows.map((row) => row.effectivePosition),
    [1, 4, null],
  );
  assert.equal(before.unassignedCount, 1);
  assert.deepEqual(before.duplicatePositions, []);

  // Assigning the unknown import to Disc 3 clears unassignedCount and places it between 1 and 4.
  const assigned = model.buildGroupingDiscSummary(items, 'd4', coverages, { 'rep-x': 3 });
  assert.deepEqual(
    assigned.previewRows.map((row) => row.effectivePosition),
    [1, 3, 4],
  );
  assert.equal(assigned.unassignedCount, 0);
  assert.deepEqual(assigned.duplicatePositions, []);
  assert.equal(assigned.previewRows[1].statusLabel, 'Set to Disc 3 by you');

  // Assigning it to Disc 1 flags a duplicate disc warning.
  const duplicate = model.buildGroupingDiscSummary(items, 'd4', coverages, { 'rep-x': 1 });
  assert.deepEqual(duplicate.duplicatePositions, [1]);
});

test('metadataDiffers and canCombinePhysicalCopies reflect entry agreement and physical parts', () => {
  const a = makeItem('a', { folder: 'disc-1' });
  const b = makeItem('b', { folder: 'disc-2' });
  assert.equal(model.metadataDiffers([a, b]), false);
  assert.equal(model.canCombinePhysicalCopies([a, b]), false);

  const differentTitle = makeItem('c', { title: 'Other Album' });
  assert.equal(model.metadataDiffers([a, differentTitle]), true);

  const withPart1 = makeItem('p1', {
    components: [{ id: 'c1', kind: 'optical_disc', position: 1, label: 'Disc 1' }],
  });
  const withPart2 = makeItem('p2', {
    components: [{ id: 'c2', kind: 'optical_disc', position: 1, label: 'Disc 2' }],
  });
  assert.equal(model.canCombinePhysicalCopies([withPart1, b]), false);
  assert.equal(model.canCombinePhysicalCopies([withPart1, withPart2]), true);
});
