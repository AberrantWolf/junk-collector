import type { components } from '../generated/api';

// What the Identity tab works out without React: how a match lines up with
// the entry's own files, where the name in use came from, and which covers
// can be offered or deleted. Owned by chunk E2; tested by
// tests/identity-model.mjs.

type S = components['schemas'];
type Layout = S['MetadataMusicLayout'];
type Coverage = S['MusicAlbumCoverage'];
type Availability = S['MusicTrackAvailability'];
type Asset = S['PresentedAsset'];
type ResolvedText = S['ResolvedMetadataText'];

// One import of the entry's files, as the comparison needs it.
export type FileSource = {
  id: string;
  label: string;
  disc: number | null;
  trackCount: number | null;
  discId: string | null;
};
// Lengths of one import's tracks, by track number.
export type FileLengths = Map<string, Map<number, number | null>>;

export type TrackRow = {
  position: number;
  title: string;
  matchMs: number | null;
  fileMs: number | null;
  differs: boolean;
};
// How a disc's own ID relates to the match: the match lists it ("same"), the
// match lists other IDs ("not_listed"), the match lists none, or the import
// recorded none (a digital album, or a rip without a table of contents).
export type DiscIdFit = 'same' | 'not_listed' | 'none_listed' | 'none_recorded';
export type DiscComparison = {
  position: number;
  matchTracks: number;
  // The import shown for this disc, or none when no import lines up with it.
  file: FileSource | null;
  // Further imports of the same disc, for example a second copy.
  otherImports: number;
  discId: DiscIdFit | null;
  tracks: TrackRow[];
};
export type Comparison = {
  discs: DiscComparison[];
  // Imports that line up with no disc of the match.
  unplaced: FileSource[];
  // A short verdict for the card: track counts and disc IDs, nothing more.
  summary: string;
  agrees: boolean;
  // The entry has no imports at all, so there is nothing to compare: the
  // summary is neutral and no verdict is given.
  nothingToCompare: boolean;
};

// A length that differs by more than this is pointed out. Listed lengths
// are rounded and rips can carry a little extra silence, so a couple of
// seconds is normal.
export const LENGTH_TOLERANCE_MS = 2000;

export function fileSources(coverage: Coverage | undefined): FileSource[] {
  return (coverage?.sources ?? []).map((source) => ({
    id: source.source_representation_id,
    label: source.file_label,
    disc: source.assigned_medium_position ?? source.medium_position ?? null,
    trackCount: source.track_count ?? null,
    discId: source.recorded_disc_id ?? null,
  }));
}

// Track lengths from the playback track list: decoded frames over the
// sample rate. A track without a known sample rate has no length here
// rather than a guessed one.
// The list has a row per playable version of each track (the original, and
// each extra format); the original's row is read first and wins, since an
// extra format's row reports the source's frames at its own rate.
export function fileLengths(rows: Availability[]): FileLengths {
  const lengths: FileLengths = new Map();
  for (const row of [...rows.filter((row) => !row.profile), ...rows.filter((row) => row.profile)]) {
    if (lengths.get(row.source_representation_id)?.has(row.track_position)) continue;
    const rate = row.audio_format?.sample_rate ?? (row.profile ? 44100 : undefined);
    const frames = Number(row.frame_count);
    const ms =
      rate && Number.isFinite(frames) && frames > 0 ? Math.round((frames * 1000) / rate) : null;
    let source = lengths.get(row.source_representation_id);
    if (!source) {
      source = new Map();
      lengths.set(row.source_representation_id, source);
    }
    source.set(row.track_position, ms);
  }
  return lengths;
}

// Lines each import up with one disc of the match: first by the disc's own
// ID, then by the disc number the import was given, then, when what is left
// is one disc and one import, those two. An import that fits none of these
// is reported as not lining up, never forced onto a disc.
function place(layout: Layout, sources: FileSource[]): Map<number, FileSource[]> {
  const placed = new Map<number, FileSource[]>(layout.discs.map((disc) => [disc.position, []]));
  const left: FileSource[] = [];
  for (const source of sources) {
    const byId = source.discId
      ? layout.discs.find((disc) => disc.disc_ids.includes(source.discId!))
      : undefined;
    const byNumber =
      source.disc !== null ? layout.discs.find((disc) => disc.position === source.disc) : undefined;
    const disc = byId ?? byNumber;
    if (disc) placed.get(disc.position)!.push(source);
    else left.push(source);
  }
  const empty = layout.discs.filter((disc) => !placed.get(disc.position)!.length);
  if (empty.length === 1 && left.length === 1) {
    placed.get(empty[0].position)!.push(left[0]);
    left.length = 0;
  } else if (empty.length > 0 && left.length > 0) {
    // When disc IDs and manual disc numbers aren't available yet (e.g. a new
    // multi-disc release without Disc IDs), line up any import whose track
    // count uniquely matches one remaining disc so the user can compare lengths.
    const remainingEmpty = [...empty];
    const stillLeft: FileSource[] = [];
    for (const source of left) {
      if (source.trackCount == null) {
        stillLeft.push(source);
        continue;
      }
      const sameCountSources = left.filter((other) => other.trackCount === source.trackCount);
      const matchingDiscs = remainingEmpty.filter(
        (disc) => disc.tracks.length === source.trackCount,
      );
      if (sameCountSources.length === 1 && matchingDiscs.length === 1) {
        const target = matchingDiscs[0];
        placed.get(target.position)!.push(source);
        remainingEmpty.splice(remainingEmpty.indexOf(target), 1);
      } else {
        stillLeft.push(source);
      }
    }
    left.length = 0;
    left.push(...stillLeft);
  }
  placed.set(-1, left);
  return placed;
}

export function compareWithFiles(
  layout: Layout,
  given: FileSource[],
  lengths: FileLengths,
): Comparison {
  // An import without a recorded disc layout (a digital album) is counted by
  // the tracks the player found in it.
  const sources = given.map((source) =>
    source.trackCount === null && lengths.get(source.id)?.size
      ? { ...source, trackCount: lengths.get(source.id)!.size }
      : source,
  );
  const placed = place(layout, sources);
  const discs = layout.discs.map((disc) => {
    const imports = placed.get(disc.position)!;
    const file = imports[0] ?? null;
    const own = file ? lengths.get(file.id) : undefined;
    const discId: DiscIdFit | null = !file
      ? null
      : !file.discId
        ? 'none_recorded'
        : !disc.disc_ids.length
          ? 'none_listed'
          : disc.disc_ids.includes(file.discId)
            ? 'same'
            : 'not_listed';
    const tracks = disc.tracks.map((track) => {
      const matchMs = track.length_ms ?? null;
      const fileMs = own?.get(track.position) ?? null;
      return {
        position: track.position,
        title: track.title,
        matchMs,
        fileMs,
        differs:
          matchMs !== null && fileMs !== null && Math.abs(matchMs - fileMs) > LENGTH_TOLERANCE_MS,
      };
    });
    return {
      position: disc.position,
      matchTracks: disc.tracks.length,
      file,
      otherImports: Math.max(0, imports.length - 1),
      discId,
      tracks,
    };
  });
  const unplaced = placed.get(-1)!;
  if (!sources.length)
    return {
      discs,
      unplaced,
      summary: 'No files to compare yet.',
      agrees: false,
      nothingToCompare: true,
    };
  // An unknown count is neither a match nor a difference, so it is said as is.
  const countsKnown = discs.every((disc) => !disc.file || disc.file.trackCount !== null);
  const countsAgree = discs.every((disc) => disc.file && disc.file.trackCount === disc.matchTracks);
  const idsDisagree = discs.some((disc) => disc.discId === 'not_listed');
  const missing = discs.filter((disc) => !disc.file).length;
  const parts: string[] = [];
  if (missing)
    parts.push(
      discs.length === 1
        ? 'None of your imports lines up with this release'
        : `${missing} of ${discs.length} discs have no import that lines up`,
    );
  else if (!countsKnown) parts.push('The number of tracks in your files isn’t known');
  else parts.push(countsAgree ? 'Same number of tracks' : 'The number of tracks differs');
  if (discs.some((disc) => disc.discId === 'same') && !idsDisagree)
    parts.push('the disc ID matches');
  if (idsDisagree) parts.push('your disc ID isn’t listed for this release');
  const lengthsDiffer = discs.reduce(
    (count, disc) => count + disc.tracks.filter((track) => track.differs).length,
    0,
  );
  if (lengthsDiffer)
    parts.push(
      `${lengthsDiffer} ${lengthsDiffer === 1 ? 'track length differs' : 'track lengths differ'}`,
    );
  if (unplaced.length)
    parts.push(
      `${unplaced.length === 1 ? '1 import' : `${unplaced.length} imports`} not on this release`,
    );
  const summary = parts.join('; ') + '.';
  return {
    discs,
    unplaced,
    summary: summary[0].toUpperCase() + summary.slice(1),
    agrees: !missing && countsAgree && !idsDisagree && !unplaced.length && !lengthsDiffer,
    nothingToCompare: false,
  };
}

export function formatLength(ms: number | null): string {
  if (ms === null) return '—';
  const seconds = Math.round(ms / 1000);
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`;
}

// Where the name in use came from, in words. `added` says whether the entry
// was made from imported files or typed in without any.
export function nameSource(
  text: ResolvedText | undefined | null,
  fromFiles: boolean,
  provider: (id: string) => string,
): string {
  if (!text) return 'Not set';
  if (text.source.source === 'manual') return 'Typed by you';
  if (text.source.source === 'candidate')
    return `From the match (${provider(text.source.identity.provider)})`;
  return fromFiles ? 'From the imported files' : 'Typed when the entry was added';
}

// Pictures offered as the cover: covers that aren't hidden, plus whatever
// picture is chosen or shown now, so an older choice of a photo or scan is
// still visible and can be changed.
export function coverChoices(
  assets: Asset[],
  chosen: string | null | undefined,
  shown: string | null | undefined,
): Asset[] {
  return assets.filter(
    (asset) =>
      !asset.archived &&
      asset.kind !== 'document' &&
      (asset.kind === 'cover' || asset.id === chosen || asset.id === shown),
  );
}

// Why a cover can't be deleted right now, or nothing when it can. The
// server refuses the chosen cover too; this says so before anyone asks.
export function deleteBlocked(
  asset: Pick<Asset, 'id'>,
  chosen: string | null | undefined,
): string | undefined {
  return asset.id === chosen
    ? 'This is the cover you chose. Choose another cover or the automatic cover first.'
    : undefined;
}

function uniqueFormats(formats: readonly (string | null | undefined)[]): string[] {
  const seen = new Set<string>();
  const result: string[] = [];
  for (const format of formats) {
    const trimmed = format?.trim();
    if (trimmed && !seen.has(trimmed)) {
      seen.add(trimmed);
      result.push(trimmed);
    }
  }
  return result;
}

function formatLabelForKind(
  kind: Layout['release_kind'] | undefined,
  formats: readonly string[],
): string | undefined {
  if (kind === 'digital_only') return 'Digital-only';
  if (kind === 'physical_cd') {
    if (!formats.length || formats.every((format) => format.toUpperCase() === 'CD')) {
      return 'Physical CD';
    }
    return `Physical CD (${formats.join(', ')})`;
  }
  return formats.length ? formats.join(', ') : undefined;
}

export function musicReleaseFormatLabel(
  layout: Pick<Layout, 'release_kind' | 'discs'> | null | undefined,
): string | undefined {
  if (!layout) return undefined;
  const formats = uniqueFormats(layout.discs.map((disc) => disc.format));
  return formatLabelForKind(layout.release_kind, formats);
}

export function digitalMatchFormatLabel(
  media: readonly { format?: string | null }[] | undefined,
): string | undefined {
  if (!media?.length) return undefined;
  const formats = uniqueFormats(media.map((medium) => medium.format));
  if (!formats.length) return undefined;
  const allKnown = media.every((medium) => !!medium.format?.trim());
  const isDigital = (format: string) => format.toLowerCase() === 'digital media';
  const isCd = (format: string) => {
    const upper = format.toUpperCase();
    return upper === 'DUALDISC' || (upper.includes('CD') && !upper.includes('VCD'));
  };
  if (allKnown && formats.every(isDigital)) return 'Digital-only';
  if (formats.some(isCd) && !formats.some(isDigital)) {
    return formatLabelForKind('physical_cd', formats);
  }
  return formats.join(', ');
}

// Plain facts that tell one match from another: for a MusicBrainz release
// its ID (with a link), edition, release format and language; for a game
// catalog row its system, region, serial, version and category. Read only from
// the typed details the server passes; anything else is left out.
export type MatchFact = { label: string; value: string; href?: string };
export function isPseudoRelease(
  candidate: Pick<S['MetadataCandidateView'], 'identity' | 'details'> | undefined,
): boolean {
  if (!candidate || candidate.identity.provider !== onlineSearchProvider) return false;
  const details = (candidate.details ?? {}) as Record<string, unknown>;
  return details.status === 'Pseudo-Release';
}

const MBID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
export function matchFacts(
  candidate: Pick<S['MetadataCandidateView'], 'identity' | 'details'> &
    Partial<Pick<S['MetadataCandidateView'], 'music_layout'>>,
): MatchFact[] {
  const details = (candidate.details ?? {}) as Record<string, unknown>;
  const text = (key: string) =>
    typeof details[key] === 'string' && (details[key] as string).trim()
      ? (details[key] as string)
      : undefined;
  const facts: MatchFact[] = [];
  const add = (label: string, value: string | undefined, href?: string) => {
    if (value) facts.push(href ? { label, value, href } : { label, value });
  };
  if (candidate.identity.provider === 'org.junk.providers.musicbrainz') {
    const id = candidate.identity.provider_record_id;
    add(
      'MusicBrainz release',
      id,
      MBID.test(id) ? `https://musicbrainz.org/release/${id}` : undefined,
    );
    add('Status', text('status'));
    add('Edition', text('disambiguation'));
    add('Release format', musicReleaseFormatLabel(candidate.music_layout));
    add('Language', text('language'));
    const media = Array.isArray(details.media) ? details.media.length : 0;
    if (media) add('Discs', String(media));
  } else if (candidate.identity.provider === 'org.junk.providers.local-dat') {
    add('System', text('system'));
    add('Region', text('region'));
    add('Serial', text('serial'));
    add('Version', text('version'));
    add('Category', text('category'));
    const files = Array.isArray(details.files) ? details.files.length : 0;
    if (files) add('Files in the catalog row', String(files));
    add('Catalog record', candidate.identity.provider_record_id);
  }
  return facts;
}

// Which identity tools an entry's type offers, from what the server sends
// with the review, never from the type's id: an online album search and
// covers from another release when those providers apply to the type, a
// System choice when the type has systems to choose from, and
// identification against game catalogs when the server offers it.
export const onlineSearchProvider = 'org.junk.providers.musicbrainz';
export const onlineCoverProvider = 'org.junk.providers.cover-art-archive';
export type IdentityTools = {
  onlineSearch: boolean;
  otherReleaseCovers: boolean;
  systemChoice: boolean;
  catalogIdentification: boolean;
};
export function identityTools(
  review:
    | Pick<S['MetadataReviewView'], 'providers' | 'recognized_systems' | 'catalog_identification'>
    | undefined,
): IdentityTools {
  const applies = (id: string) =>
    review?.providers.some(
      (provider) => provider.id === id && provider.availability !== 'inapplicable',
    ) ?? false;
  return {
    onlineSearch: applies(onlineSearchProvider),
    otherReleaseCovers: applies(onlineCoverProvider),
    systemChoice: !!review?.recognized_systems.length,
    catalogIdentification: !!review?.catalog_identification,
  };
}

// A match's source by the name the server gives it; never a raw provider id.
export function sourceName(
  review: Pick<S['MetadataReviewView'], 'provider_labels' | 'candidates'>,
  provider: string,
): string {
  return (
    review.provider_labels[provider] ??
    review.candidates.find((candidate) => candidate.identity.provider === provider)
      ?.provider_label ??
    'another source'
  );
}
