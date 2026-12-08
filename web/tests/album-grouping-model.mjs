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
  assert.ok(assigned.previewRows[1].statusLabel.includes('3'));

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
  assert.deepEqual(model.sanitizeCopyMap([a, b], { 'spec-a': 'spec-b' }), {});
  assert.deepEqual(
    model.sanitizeCopyMap([withPart1, withPart2, a], {
      'spec-p1': 'spec-p2',
      'spec-a': 'spec-p2',
    }),
    { 'spec-p1': 'spec-p2' },
  );
  // Original inventory_title takes precedence over a generic inbox folder like "cds".
  const fromInbox = makeItem('i1', { folder: 'cds', inventoryTitle: 'ff6 balance 1' });
  assert.equal(model.entryOriginLabel(fromInbox), 'ff6 balance 1');
});

test('defaultDestinationId prefers existing multi-disc album and same-copy assembly checks compatibility', () => {
  const single = makeItem('new-disc-2', { inventoryTitle: 'ff6 balance 2' });
  const existing = makeItem('album-134', { inventoryTitle: 'ff6 balance 1' });
  existing.captures = [
    { id: 'c1', origin: { kind: 'server_folder', folder: 'cds' }, representations: [] },
    { id: 'c3', origin: { kind: 'server_folder', folder: 'cds' }, representations: [] },
    { id: 'c4', origin: { kind: 'server_folder', folder: 'cds' }, representations: [] },
  ];
  assert.equal(model.defaultDestinationId([single, existing]), 'album-134');

  const d1 = makeItem('d1', { inventoryTitle: 'ff6 balance 1' });
  const d3 = makeItem('d3', { inventoryTitle: 'ff6 balance 3' });
  d1.specimens[0].ownership = 'owned';
  d1.specimens[0].possession = 'present';
  d3.specimens[0].ownership = 'owned';
  d3.specimens[0].possession = 'present';
  d1.accuraterip = [{ status: 'verified' }];
  d3.accuraterip = [{ status: 'mismatched' }];
  const verifiedSummary = model.ripHealthSummary(d1);
  const mismatchedSummary = model.ripHealthSummary(d3);
  assert.ok(verifiedSummary && mismatchedSummary);
  assert.notEqual(verifiedSummary, mismatchedSummary);

  const coverages = {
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
        track_count: 12,
        medium_position: 3,
        assigned_medium_position: null,
        match_state: 'disc_id_matched',
      },
    ]),
  };
  const summary = model.buildGroupingDiscSummary([d1, d3], 'd1', coverages, {});
  assert.deepEqual(summary.missingPositions, [2, 4]);
  assert.equal(summary.rows[0].trackCountMismatch, false);
  assert.equal(summary.rows[1].trackCountMismatch, true);
  assert.equal(model.canAssembleSamePhysicalCopy([d1, d3], summary), true);
  assert.deepEqual(model.buildSamePhysicalCopyAssembly([d1, d3], 'd1'), [
    { destination: 'spec-d1', sources: ['spec-d3'] },
  ]);

  // Active loan blocks same-copy assembly.
  d3.specimens[0].loans = [{ returned_at: null }];
  assert.equal(model.canAssembleSamePhysicalCopy([d1, d3], summary), false);
});
