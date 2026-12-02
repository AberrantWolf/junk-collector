import type { components } from '../generated/api';

type S = components['schemas'];
type Item = S['PresentedItem'];
type Coverage = S['MusicAlbumCoverage'];
type DiscSource = S['MusicDiscSourceCoverage'];
type Medium = S['MusicMediumCoverage'];

export type GroupingDiscRow = {
  itemId: string;
  itemTitle: string;
  originLabel: string | null;
  source: DiscSource;
  effectivePosition: number | null;
  isOverridden: boolean;
  statusLabel: string;
};

export type GroupingDiscSummary = {
  media: Medium[];
  rows: GroupingDiscRow[];
  previewRows: GroupingDiscRow[];
  duplicatePositions: number[];
  unassignedCount: number;
};

/**
 * Folder or import name that distinguishes an entry when several discs share
 * the same album title and artist.
 */
export function entryOriginLabel(item: Item): string | null {
  const folders = [
    ...new Set(
      item.captures
        .map((capture) =>
          capture.origin?.kind === 'server_folder' ? capture.origin.folder?.trim() || '' : '',
        )
        .filter(Boolean),
    ),
  ];
  if (folders.length > 0) return folders.join(', ');
  const raw = item.inventory_title?.trim();
  if (raw && raw.toLowerCase() !== item.title.trim().toLowerCase()) return raw;
  return null;
}

/**
 * Short disc + track summary for one entry from its music disc coverage, e.g.
 * "Disc 1 of 4 · 17 tracks" or "Disc unassigned · 17 tracks".
 */
export function entryDiscSummary(item: Item, coverage?: Coverage): string | null {
  if (!item.supports_listening || !coverage || coverage.sources.length === 0) return null;
  const totalDiscs = coverage.media.length;
  const positions = [
    ...new Set(
      coverage.sources
        .map((source) => source.assigned_medium_position ?? source.medium_position ?? null)
        .filter((position): position is number => position != null),
    ),
  ].sort((a, b) => a - b);
  const trackCounts = coverage.sources
    .map((source) => source.track_count)
    .filter((count): count is number => count != null);
  const totalTracks = trackCounts.reduce((sum, count) => sum + count, 0);
  const parts: string[] = [];
  if (positions.length === 1) {
    parts.push(totalDiscs > 1 ? `Disc ${positions[0]} of ${totalDiscs}` : `Disc ${positions[0]}`);
  } else if (positions.length > 1) {
    parts.push(
      totalDiscs > 1
        ? `Discs ${positions.join(', ')} of ${totalDiscs}`
        : `Discs ${positions.join(', ')}`,
    );
  } else if (
    totalDiscs > 1 ||
    coverage.sources.some((source) =>
      [
        'needs_assignment',
        'disc_id_not_listed',
        'ambiguous_disc_id',
        'assignment_conflicts_with_disc_id',
      ].includes(source.match_state),
    )
  ) {
    parts.push('Disc unassigned');
  }
  if (trackCounts.length > 0) {
    parts.push(totalTracks === 1 ? '1 track' : `${totalTracks} tracks`);
  }
  return parts.length > 0 ? parts.join(' · ') : null;
}

/**
 * Combined distinguishing line for an entry: disc/tracks + import folder/name.
 */
export function entryDetailLine(item: Item, coverage?: Coverage): string {
  return [entryDiscSummary(item, coverage), entryOriginLabel(item)].filter(Boolean).join(' · ');
}

/**
 * Label for an entry in choosers: title and artist, disambiguated with disc
 * and import details when several entries share the same album name.
 */
export function entryLabel(
  items: readonly Item[],
  index: number,
  coverages?: Record<string, Coverage>,
): string {
  const item = items[index];
  const base = [item.title, item.subtitle].filter(Boolean).join(' · ');
  const colliding = items.filter(
    (other) => [other.title, other.subtitle].filter(Boolean).join(' · ') === base,
  );
  if (colliding.length <= 1) return base;
  const detail = entryDetailLine(item, coverages?.[item.id]);
  if (!detail) return `${base} (entry ${index + 1})`;
  const sameDetail = colliding.filter(
    (other) => entryDetailLine(other, coverages?.[other.id]) === detail,
  );
  return sameDetail.length > 1 ? `${base} (${detail}, entry ${index + 1})` : `${base} (${detail})`;
}

export function discMatchLabel(source: DiscSource, overriddenPosition?: number): string {
  if (overriddenPosition != null) return `Set to Disc ${overriddenPosition} by you`;
  switch (source.match_state) {
    case 'disc_id_matched':
      return 'Matched by Disc ID';
    case 'curator_assigned':
      return 'Chosen by you';
    case 'single_medium':
      return 'Only disc on this release';
    case 'no_release':
      return 'No release chosen yet';
    case 'no_layout':
      return 'Track layout not recorded';
    case 'needs_assignment':
      return 'Not matched to a disc yet';
    case 'disc_id_not_listed':
      return 'Disc ID not listed on release';
    case 'ambiguous_disc_id':
      return 'Matches more than one disc';
    case 'assignment_conflicts_with_disc_id':
      return 'Chosen disc conflicts with Disc ID';
    case 'track_layout_mismatch':
      return 'Tracks differ from this release disc';
  }
}

/**
 * Build the per-disc rows and sorted preview layout for the entries being
 * combined, incorporating any manual disc overrides chosen on this screen.
 */
export function buildGroupingDiscSummary(
  items: readonly Item[],
  destinationId: string,
  coverages: Record<string, Coverage>,
  overrides: Record<string, number>,
): GroupingDiscSummary {
  const destinationCoverage = coverages[destinationId];
  const fallbackMedia =
    items.map((item) => coverages[item.id]).find((coverage) => (coverage?.media.length ?? 0) > 0)
      ?.media ?? [];
  const media =
    (destinationCoverage?.media.length ?? 0) > 0 ? destinationCoverage!.media : fallbackMedia;

  const rows: GroupingDiscRow[] = [];
  for (const item of items) {
    const coverage = coverages[item.id];
    if (!coverage) continue;
    const originLabel = entryOriginLabel(item);
    for (const source of coverage.sources) {
      const override = overrides[source.source_representation_id];
      const effectivePosition =
        override ?? source.assigned_medium_position ?? source.medium_position ?? null;
      rows.push({
        itemId: item.id,
        itemTitle: item.title,
        originLabel,
        source,
        effectivePosition,
        isOverridden: override != null,
        statusLabel: discMatchLabel(source, override),
      });
    }
  }

  const counts = new Map<number, number>();
  for (const row of rows) {
    if (row.effectivePosition != null) {
      counts.set(row.effectivePosition, (counts.get(row.effectivePosition) ?? 0) + 1);
    }
  }
  const duplicatePositions = [...counts.entries()]
    .filter(([, count]) => count > 1)
    .map(([position]) => position)
    .sort((a, b) => a - b);
  const unassignedCount =
    media.length > 1 ? rows.filter((row) => row.effectivePosition == null).length : 0;

  const previewRows = [...rows].sort((left, right) => {
    const a = left.effectivePosition ?? Number.MAX_SAFE_INTEGER;
    const b = right.effectivePosition ?? Number.MAX_SAFE_INTEGER;
    return a - b;
  });

  return { media, rows, previewRows, duplicatePositions, unassignedCount };
}

/**
 * True when the entries to combine disagree on title, artist, match or cover,
 * so the user needs to pick which entry's metadata to keep.
 */
export function metadataDiffers(items: readonly Item[]): boolean {
  if (items.length <= 1) return false;
  const first = items[0];
  const candidateOf = (item: Item) => item.effective_metadata.candidate?.provider_record_id ?? '';
  return items.some(
    (item) =>
      item.title !== first.title ||
      item.subtitle !== first.subtitle ||
      (item.primary_artwork ?? '') !== (first.primary_artwork ?? '') ||
      candidateOf(item) !== candidateOf(first),
  );
}

/**
 * Combining two physical copies into one set only works when both copies have
 * physical components recorded (the server rejects empty-component assemblies).
 */
export function canCombinePhysicalCopies(items: readonly Item[]): boolean {
  const copiesWithParts = items
    .flatMap((item) => item.specimens)
    .filter((c) => c.components.length > 0);
  return copiesWithParts.length >= 2;
}
