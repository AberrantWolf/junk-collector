import type { components } from '../generated/api';

// What the Overview tab's "Edit tracks" saves, worked out without React or
// the network so model tests can check it (tests/track-edits-model.mjs). The
// Edit tracks dialog only renders and sends what this file decides.
//
// Track choices are saved in the entry's own record of track changes
// (`track_overrides`): one row per source track, each field either a value
// the person chose or null for "work it out automatically". Every function
// here keeps what it was not asked to change, including fields this version
// does not know, so an edit never drops an earlier choice.

type Availability = components['schemas']['MusicTrackAvailability'];
export type Saved = Record<string, unknown>;

export function object(value: unknown): Saved {
  return value && typeof value === 'object' && !Array.isArray(value) ? (value as Saved) : {};
}
export function savedTrackChanges(payload: unknown): Saved[] {
  const list = object(payload).track_overrides;
  return Array.isArray(list) ? list.map(object) : [];
}
const sameTrack = (row: Saved, source: string, position: number) =>
  row.source_representation_id === source && Number(row.track_position) === position;
const chosen = (row: Saved) =>
  Object.entries(row).some(
    ([key, value]) =>
      key !== 'source_representation_id' && key !== 'track_position' && value != null,
  );

// One track's change. A field left undefined keeps what is saved; null puts
// it back to automatic.
export type TrackChange = {
  source: string;
  position: number;
  title?: string | null;
  disc?: number | null;
  number?: number | null;
  album?: boolean | null;
};

// Applies changes to the saved rows. A row with nothing chosen any more is
// dropped, since an empty row means the same as no row.
export function applyTrackChanges(existing: Saved[], changes: TrackChange[]): Saved[] {
  const next = existing.map((row) => ({ ...row }));
  for (const change of changes) {
    let row = next.find((value) => sameTrack(value, change.source, change.position));
    if (!row) {
      row = {
        source_representation_id: change.source,
        track_position: change.position,
        title: null,
        disc_position: null,
        display_position: null,
        album_selected: null,
      };
      next.push(row);
    }
    if (change.title !== undefined) row.title = change.title;
    if (change.disc !== undefined) row.disc_position = change.disc;
    if (change.number !== undefined) row.display_position = change.number;
    if (change.album !== undefined) row.album_selected = change.album;
  }
  return next.filter(chosen);
}

// The form's view of one track, as text so a half-typed number is kept.
export type TrackForm = {
  title: string;
  disc: string;
  number: string;
  album: 'auto' | 'include' | 'exclude';
};
export function trackForm(row: Availability, saved: Saved[]): TrackForm {
  const choice = saved.find((value) =>
    sameTrack(value, row.source_representation_id, row.track_position),
  )?.album_selected;
  return {
    title: row.title,
    disc: row.disc_position ? String(row.disc_position) : '',
    number: String(row.display_position ?? row.track_position),
    album: choice === true ? 'include' : choice === false ? 'exclude' : 'auto',
  };
}
// A number field holds a whole number from 1 to 65535, or nothing.
export function numberProblem(text: string): boolean {
  const value = text.trim();
  return value !== '' && !(/^\d+$/.test(value) && Number(value) >= 1 && Number(value) <= 65535);
}
const numberOrNull = (text: string) => (text.trim() ? Number(text.trim()) : null);
// Only fields the person changed become part of the change, so saving a
// title never pins a disc number or a version that was worked out for them.
export function formChange(
  source: string,
  position: number,
  opened: TrackForm,
  now: TrackForm,
): TrackChange | undefined {
  const change: TrackChange = { source, position };
  let changed = false;
  if (now.title.trim() !== opened.title.trim()) {
    change.title = now.title.trim() || null;
    changed = true;
  }
  if (now.disc.trim() !== opened.disc.trim()) {
    change.disc = numberOrNull(now.disc);
    changed = true;
  }
  if (now.number.trim() !== opened.number.trim()) {
    change.number = numberOrNull(now.number);
    changed = true;
  }
  if (now.album !== opened.album) {
    change.album = now.album === 'auto' ? null : now.album === 'include';
    changed = true;
  }
  return changed ? change : undefined;
}

// Which disc of the chosen release each CD import is (`disc_assignments`).
// Stale assignments left over from other releases are dropped so each source
// keeps at most one current assignment.
export type DiscAssignment = { source: string; position: number | null };
export function applyDiscAssignments(
  existing: unknown,
  release: string,
  changes: DiscAssignment[],
): Saved[] {
  const rows = Array.isArray(existing) ? existing.map(object) : [];
  const touched = new Set(changes.map((change) => change.source));
  return [
    ...rows.filter(
      (row) => row.release_id === release && !touched.has(String(row.source_representation_id)),
    ),
    ...changes
      .filter((change) => change.position)
      .map((change) => ({
        source_representation_id: change.source,
        release_id: release,
        medium_position: change.position,
      })),
  ];
}

// Copies the album could play from, when it holds more than one, such as a
// CD set and a digital purchase of the same album. Originals are alternative
// copies only when they cover the same album disc: CD rips form one copy, and
// each digital purchase joins the first copy whose discs it doesn't repeat, so
// two purchases holding disc 1 and disc 2 stay one copy. Extra formats are
// not compared, only originals.
type CopySource = { positions: Set<number>; discs: Set<number>; used: boolean };
export type AlbumCopy = {
  key: string;
  label: string;
  used: boolean;
  sources: Map<string, CopySource>;
};
export function albumCopies(
  rows: Availability[],
  sourceLabel: (id: string) => string,
): AlbumCopy[] {
  const fileSources = new Set(
    rows.filter((row) => !row.profile).map((row) => row.source_representation_id),
  );
  const sources = new Map<string, CopySource>();
  for (const row of rows) {
    const file = fileSources.has(row.source_representation_id);
    if (file ? !!row.profile : row.profile?.codec !== 'flac') continue;
    const source = sources.get(row.source_representation_id) || {
      positions: new Set<number>(),
      discs: new Set<number>(),
      used: false,
    };
    source.positions.add(row.track_position);
    source.discs.add(row.disc_position ?? 1);
    if (row.album_selection !== 'excluded') source.used = true;
    sources.set(row.source_representation_id, source);
  }
  type Copy = {
    key: string;
    sources: Map<string, CopySource>;
    discs: Set<number>;
    rips: number;
    files: string[];
  };
  const copies: Copy[] = [];
  const rips = [...sources].filter(([id]) => !fileSources.has(id));
  if (rips.length)
    copies.push({
      key: 'discs',
      sources: new Map(rips),
      discs: new Set(rips.flatMap(([, source]) => [...source.discs])),
      rips: rips.length,
      files: [],
    });
  for (const [id, source] of sources) {
    if (!fileSources.has(id)) continue;
    let copy = copies.find((copy) => ![...source.discs].some((disc) => copy.discs.has(disc)));
    if (!copy) {
      copy = { key: id, sources: new Map(), discs: new Set(), rips: 0, files: [] };
      copies.push(copy);
    }
    copy.sources.set(id, source);
    for (const disc of source.discs) copy!.discs.add(disc);
    copy.files.push(id);
  }
  if (copies.length < 2) return [];
  return copies.map((copy) => ({
    key: copy.key,
    sources: copy.sources,
    used: [...copy.sources.values()].some((source) => source.used),
    label: [
      copy.rips ? `CD rips (${copy.rips} ${copy.rips === 1 ? 'disc' : 'discs'})` : '',
      copy.files.length === 1
        ? `Digital files · ${sourceLabel(copy.files[0])}`
        : copy.files.length
          ? `${copy.files.length} digital purchases`
          : '',
    ]
      .filter(Boolean)
      .join(' + '),
  }));
}
// Plays the album from one copy and leaves the others out; the others stay
// saved and playable on their own. An empty key puts back copies that were
// left out whole. Choices inside the chosen copy, such as an MP3 beside a
// WAV, are kept. `rows` must be the current tracks, not a shown list that
// may predate the last change.
export function copyChanges(rows: Availability[], key: string): TrackChange[] {
  const changes: TrackChange[] = [];
  for (const copy of albumCopies(rows, () => ''))
    for (const [source, value] of copy.sources) {
      const album = key && copy.key !== key ? false : !value.used ? null : undefined;
      if (album !== undefined)
        for (const position of value.positions) changes.push({ source, position, album });
    }
  return changes;
}

// Originals that hold the same tracks in more than one format, for example a
// purchase with MP3 and WAV folders. Each offers one album-wide choice. A
// copy the album doesn't use offers none; picking one there would quietly
// bring that copy back ("Plays from" handles copies).
export type FormatChoice = { source: string; label: string; codecs: string[]; current: string };
export function formatChoices(rows: Availability[]): FormatChoice[] {
  const sources = new Map<
    string,
    { label: string; codecs: Map<string, { included: number; total: number }> }
  >();
  for (const row of rows) {
    if (row.profile || !row.audio_format) continue;
    const source = sources.get(row.source_representation_id) || {
      label: row.source_label,
      codecs: new Map(),
    };
    const count = source.codecs.get(row.audio_format.codec) || { included: 0, total: 0 };
    count.total++;
    if (row.album_selection === 'included') count.included++;
    source.codecs.set(row.audio_format.codec, count);
    sources.set(row.source_representation_id, source);
  }
  return [...sources.entries()]
    .filter(
      ([, source]) =>
        source.codecs.size > 1 && [...source.codecs.values()].some((count) => count.included > 0),
    )
    .map(([source, value]) => {
      const codecs = [...value.codecs.entries()];
      const used = codecs.filter(([, count]) => count.included > 0);
      return {
        source,
        label: value.label,
        codecs: codecs.map(([codec]) => codec),
        current: used.length === 1 && used[0][1].included === used[0][1].total ? used[0][0] : '',
      };
    });
}
// Plays every track of one original from one format, such as WAV instead of
// MP3. An empty codec puts each track back to automatic (best quality).
export function formatChanges(rows: Availability[], source: string, codec: string): TrackChange[] {
  return rows
    .filter((row) => row.source_representation_id === source && !row.profile)
    .map((row) => ({
      source,
      position: row.track_position,
      album: codec ? row.audio_format?.codec === codec : null,
    }));
}

// The form's "In the album" value for each source track, by versionKey.
export type Version = TrackForm['album'];
export type Versions = Record<string, Version>;
export const versionKey = (source: string, position: number) => `${source}/${position}`;
const asVersion = (album: boolean | null): Version =>
  album === true ? 'include' : album === false ? 'exclude' : 'auto';

// The tracks as the form would leave them, so "Plays from" and "Album uses"
// show what Save will write rather than the last thing picked. A track the
// form has not changed keeps what the server says; one put back to
// Automatic after being left out is counted as in the album again.
export function rowsAsForm(rows: Availability[], opened: Versions, now: Versions): Availability[] {
  return rows.map((row) => {
    const key = versionKey(row.source_representation_id, row.track_position);
    const was = opened[key],
      is = now[key];
    if (is === undefined || is === was) return row;
    const selection =
      is === 'include'
        ? 'included'
        : is === 'exclude'
          ? 'excluded'
          : was === 'exclude'
            ? 'included'
            : row.album_selection;
    return { ...row, album_selection: selection };
  });
}
// What a "Plays from" pick does to the form. `rows` are the current tracks
// from the server. Copies it leaves out are set out; a copy that the form
// has left out wholly starts again from what it showed when the form
// opened. The chosen copy, if the form already plays it, is not touched, so
// an "Album uses" choice inside it stays.
export function pickCopy(
  rows: Availability[],
  opened: Versions,
  now: Versions,
  key: string,
): Versions {
  const shown = albumCopies(rowsAsForm(rows, opened, now), () => '');
  const touched = new Set<string>();
  for (const copy of albumCopies(rows, () => '')) {
    const inUse = shown.find((value) => value.key === copy.key)?.used;
    if ((key && copy.key !== key) || !inUse)
      for (const [source, value] of copy.sources)
        for (const position of value.positions) touched.add(versionKey(source, position));
  }
  const next = { ...now };
  for (const value of touched) next[value] = opened[value] ?? 'auto';
  for (const change of copyChanges(rows, key)) {
    const value = versionKey(change.source, change.position);
    if (touched.has(value) && change.album !== undefined) next[value] = asVersion(change.album);
  }
  return next;
}
// What an "Album uses" pick does to the form: every original track of that
// import follows the chosen format.
export function pickFormat(
  rows: Availability[],
  now: Versions,
  source: string,
  codec: string,
): Versions {
  const next = { ...now };
  for (const change of formatChanges(rows, source, codec))
    next[versionKey(change.source, change.position)] = asVersion(change.album ?? null);
  return next;
}
// What "Plays from" shows for the form: the one copy in use, "" when every
// copy is, or "mixed".
export function shownCopy(copies: AlbumCopy[]): string {
  const used = copies.filter((copy) => copy.used);
  return used.length === 1 && copies.length > 1
    ? used[0].key
    : used.length === copies.length
      ? ''
      : 'mixed';
}
