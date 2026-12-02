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
  expectedTrackCount: number | null;
  trackCountMismatch: boolean;
  isOverridden: boolean;
  statusLabel: string;
};

export type GroupingDiscSummary = {
  media: Medium[];
  rows: GroupingDiscRow[];
  previewRows: GroupingDiscRow[];
  duplicatePositions: number[];
  missingPositions: number[];
  unassignedCount: number;
};

/**
 * Pick the best default destination when combining entries: prefer the entry
 * that already holds the most captures (e.g. an existing multi-disc album when
 * adding a newly ripped missing disc), then an already-grouped entry, then the
 * first entry in the list.
 */
export function defaultDestinationId(items: readonly Item[]): string {
  if (items.length === 0) return '';
  let best = items[0];
  for (const item of items.slice(1)) {
    const betterCaptures = item.captures.length > best.captures.length;
    const tiedCapturesButGrouped =
      item.captures.length === best.captures.length &&
      Boolean(item.merge_group) &&
      !best.merge_group;
    if (betterCaptures || tiedCapturesButGrouped) best = item;
  }
  return best.id;
}

/**
 * Folder or import name that distinguishes an entry when several discs share
 * the same album title and artist. Prefers the entry's original inventory
 * title (e.g. "ff6 balance 1") over the inbox root folder (e.g. "cds").
 */
export function entryOriginLabel(item: Item): string | null {
  const raw = item.inventory_title?.trim();
  if (raw && raw.toLowerCase() !== item.title.trim().toLowerCase()) return raw;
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
  return null;
}

/**
 * Short rip health indicator so a curator can tell a clean rip from a damaged
 * or in-progress duplicate without opening each entry.
 */
export function ripHealthSummary(item: Item): string | null {
  if (item.import_in_progress) return 'Import in progress';
  const checks = item.accuraterip ?? [];
  if (checks.some((check) => check.status === 'mismatched')) return 'AccurateRip mismatch';
  if (checks.some((check) => check.status === 'verified')) return 'AccurateRip verified';
  if (checks.some((check) => check.status === 'ambiguous_offsets')) return 'AccurateRip matched';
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
 * Combined distinguishing line for an entry: disc/tracks + import name + rip health.
 */
export function entryDetailLine(item: Item, coverage?: Coverage): string {
  return [entryDiscSummary(item, coverage), entryOriginLabel(item), ripHealthSummary(item)]
    .filter(Boolean)
    .join(' · ');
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
  releaseSourceId: string,
  coverages: Record<string, Coverage>,
  overrides: Record<string, number>,
): GroupingDiscSummary {
  const releaseCoverage = coverages[releaseSourceId];
  const fallbackMedia =
    items.map((item) => coverages[item.id]).find((coverage) => (coverage?.media.length ?? 0) > 0)
      ?.media ?? [];
  const media = (releaseCoverage?.media.length ?? 0) > 0 ? releaseCoverage!.media : fallbackMedia;
  const mediumTracks = new Map(media.map((medium) => [medium.position, medium.track_count]));

  const rows: GroupingDiscRow[] = [];
  for (const item of items) {
    const coverage = coverages[item.id];
    if (!coverage) continue;
    const originLabel = entryOriginLabel(item);
    for (const source of coverage.sources) {
      const override = overrides[source.source_representation_id];
      const effectivePosition =
        override ?? source.assigned_medium_position ?? source.medium_position ?? null;
      const expectedTrackCount =
        effectivePosition != null ? (mediumTracks.get(effectivePosition) ?? null) : null;
      const trackCountMismatch =
        expectedTrackCount != null &&
        source.track_count != null &&
        source.track_count !== expectedTrackCount;
      rows.push({
        itemId: item.id,
        itemTitle: item.title,
        originLabel,
        source,
        effectivePosition,
        expectedTrackCount,
        trackCountMismatch,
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
  const missingPositions =
    media.length > 1
      ? media
          .map((medium) => medium.position)
          .filter((position) => !counts.has(position))
          .sort((a, b) => a - b)
      : [];
  const unassignedCount =
    media.length > 1 ? rows.filter((row) => row.effectivePosition == null).length : 0;

  const previewRows = [...rows].sort((left, right) => {
    const a = left.effectivePosition ?? Number.MAX_SAFE_INTEGER;
    const b = right.effectivePosition ?? Number.MAX_SAFE_INTEGER;
    return a - b;
  });

  return {
    media,
    rows,
    previewRows,
    duplicatePositions,
    missingPositions,
    unassignedCount,
  };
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
 * Combining two physical copies via per-copy dropdowns only works when both
 * copies already have physical components recorded.
 */
export function canCombinePhysicalCopies(items: readonly Item[]): boolean {
  const copiesWithParts = items
    .flatMap((item) => item.specimens)
    .filter((c) => c.components.length > 0);
  return copiesWithParts.length >= 2;
}

/**
 * True when all entries can be merged into one shared physical copy (each
 * entry has 1 compatible non-loaned copy, no duplicate disc positions, and
 * every copy either already has physical parts or has known disc positions).
 */
export function canAssembleSamePhysicalCopy(
  items: readonly Item[],
  discSummary: GroupingDiscSummary,
): boolean {
  if (items.length < 2 || discSummary.duplicatePositions.length > 0) return false;
  if (items.some((item) => item.specimens.length !== 1)) return false;
  const specimens = items.map((item) => item.specimens[0]);
  if (specimens.some((copy) => (copy.loans || []).some((loan) => !loan.returned_at))) {
    return false;
  }
  const first = specimens[0];
  if (
    specimens.some(
      (copy) => copy.ownership !== first.ownership || copy.possession !== first.possession,
    )
  ) {
    return false;
  }
  const positionsByItem = new Map<string, number[]>();
  for (const row of discSummary.rows) {
    if (row.effectivePosition != null) {
      const list = positionsByItem.get(row.itemId) ?? [];
      list.push(row.effectivePosition);
      positionsByItem.set(row.itemId, list);
    }
  }
  const occupied = new Set<number>();
  for (const item of items) {
    const copy = item.specimens[0];
    const discPositions =
      copy.components.length > 0
        ? copy.components.map((component) => component.position)
        : (positionsByItem.get(item.id) ?? []);
    if (discPositions.length === 0) return false;
    for (const position of discPositions) {
      if (occupied.has(position)) return false;
      occupied.add(position);
    }
  }
  return true;
}

/**
 * Build a single PhysicalSetAssembly merging every entry's copy into the
 * destination entry's copy.
 */
export function buildSamePhysicalCopyAssembly(
  items: readonly Item[],
  destinationId: string,
): { destination: string; sources: string[] }[] {
  const destItem = items.find((item) => item.id === destinationId) ?? items[0];
  const destCopy = destItem?.specimens[0];
  if (!destCopy) return [];
  const sources = items
    .filter((item) => item.id !== destItem.id)
    .map((item) => item.specimens[0]?.id)
    .filter((id): id is string => Boolean(id));
  return sources.length > 0 ? [{ destination: destCopy.id, sources }] : [];
}

/**
 * Filter a copy-assembly map to only source/target specimens that actually
 * have physical components, preventing stale sessionStorage drafts from
 * sending assemblies the server will reject.
 */
export function sanitizeCopyMap(
  items: readonly Item[],
  copyMap: Record<string, string>,
): Record<string, string> {
  const validIds = new Set(
    items
      .flatMap((item) => item.specimens)
      .filter((copy) => copy.components.length > 0)
      .map((copy) => copy.id),
  );
  if (validIds.size < 2) return {};
  const next: Record<string, string> = {};
  for (const [source, target] of Object.entries(copyMap)) {
    if (target && source !== target && validIds.has(source) && validIds.has(target)) {
      next[source] = target;
    }
  }
  return next;
}
