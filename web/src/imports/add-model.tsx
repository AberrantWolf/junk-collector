import { audioFormat } from './import-file-order';
import { type ImportPreparationChoice } from '../shared/audio-profiles';
import React, { useEffect, useRef } from '@collector/runtime';
import type { components } from '../generated/api';
import type { ReceiptFiles } from './add-sources-model';

// Shared types and small helpers for the Add page's parts. Owned by chunk A1.
// `receipt` is an email receipt whose files these are; it is recorded on the
// import's entry once that exists (add-after-import-model.ts).
export type PendingManifest = {
  key: string;
  id?: string;
  packages: Package[];
  automatic: boolean;
  prepare: boolean;
  analysis?: 'automatic' | 'preserve_only';
  audio_preparation?: S['ImportAudioPreparation'];
  reviewed_opus_import?: S['OpusImportDefault'];
  receipt?: ReceiptFiles;
};
// `destinationItem` is the existing entry a folder is added to, and
// `folderId` names the folder for the length of a check. `skipped` leaves the
// folder out of the import, and `beforeGroup` is where a grouped folder goes
// back to when it leaves its group (see add-grouping-model.ts). All are kept
// only in the browser and never sent.
export type S = components['schemas'];
export type Session = S['IntakeSession'];
export type Member = S['IntakeMemberView'];
export type Plan = S['IngestPlanPackage'];
export type Package = S['IntakePackage'] & {
  manualFileGroups?: string[];
  destinationItem?: Item;
  folderId?: string;
  skipped?: boolean;
  beforeGroup?: { destination: S['IntakeDestination']; destinationItem?: Item };
};
export type Item = S['PresentedItem'];
export type FolderLayout = 'auto' | 'items' | 'album';
export const name = (f: File) => f.webkitRelativePath || f.name;
// Names one folder for the length of a check, whatever its place in the
// list. Folder names alone are not enough: a dropped folder is named by its
// last directory, so `A/Live` and `B/Live` share a name.
export const folderKey = (entry: Package) =>
  entry.folderId ??
  JSON.stringify([
    entry.package.source.kind,
    entry.package.source.label ?? null,
    entry.package.source.package_name,
    entry.package.files[0]?.name ?? null,
  ]);
// Gives every folder of a check its own id; ids already given are kept.
export function withFolderIds(packages: Package[]): Package[] {
  const used = new Set<string>();
  return packages.map((entry) => {
    if (entry.folderId && !used.has(entry.folderId)) {
      used.add(entry.folderId);
      return entry;
    }
    const folderId = crypto.randomUUID();
    used.add(folderId);
    return { ...entry, folderId };
  });
}
export const digitalPackage = (p: Package) =>
  p.package.files.some((f) => audioFormat(f.name)) &&
  !p.package.files.some((f) => /\.(cue|toc)$/i.test(f.name));

// What the check step says about one folder before the import starts.
// - `decision`: something only a person can settle. When `blocksStart` is
//   true, Start import waits for it.
// - `note`: a fact worth knowing that needs no choice (for example, a folder
//   with no audio is saved as plain files).
// A folder with neither is ready. How many folders there are never changes
// this: ten folders are checked exactly like forty.
export type FolderCheck = { decision?: string; blocksStart: boolean; note?: string };
export function checkFolder(entry: Package, plan: Plan | undefined): FolderCheck {
  const tracks = entry.package.album_tracks;
  if (tracks && !tracks.length)
    return { decision: 'No files are chosen to play. Choose at least one.', blocksStart: true };
  if (!tracks && plan?.music_layout?.needs_attention)
    return { decision: 'Choose which files play.', blocksStart: true };
  if (entry.destination.destination !== 'separate' && !entry.destination.copy_key.trim())
    return { decision: 'Give it a copy label.', blocksStart: true };
  const blockers = plan?.blockers ?? [];
  if (blockers.some((blocker) => blocker.kind === 'ambiguous_anchors'))
    return {
      decision: 'It has several .cue or .toc files. Choose the one that describes the disc.',
      blocksStart: false,
    };
  const note = blockers.map((blocker) => blocker.message).join(' ');
  return note ? { note, blocksStart: false } : { blocksStart: false };
}

// Skipped folders are listed apart; they never count or hold Start.
export type CheckSummary = {
  decide: number[];
  noted: number[];
  ready: number[];
  skipped: number[];
  files: number;
  bytes: number;
  blocked: boolean;
};
export function checkSummary(
  packages: readonly Package[],
  plans: readonly (Plan | undefined)[],
): CheckSummary {
  const summary: CheckSummary = {
    decide: [],
    noted: [],
    ready: [],
    skipped: [],
    files: 0,
    bytes: 0,
    blocked: false,
  };
  packages.forEach((entry, index) => {
    if (entry.skipped) {
      summary.skipped.push(index);
      return;
    }
    const check = checkFolder(entry, plans[index]);
    (check.decision ? summary.decide : check.note ? summary.noted : summary.ready).push(index);
    summary.blocked ||= check.blocksStart;
    summary.files += entry.package.files.length;
    for (const file of entry.package.files) summary.bytes += file.bytes;
  });
  return summary;
}

// The short facts on a folder's one line: what plays, or how many files.
export function folderFacts(entry: Package, plan: Plan | undefined) {
  const tracks = entry.package.album_tracks ?? plan?.music_layout?.tracks;
  if (!tracks?.length) {
    const count = entry.package.files.length;
    return `${count} ${count === 1 ? 'file' : 'files'}`;
  }
  const playing = new Set(tracks.map((track) => audioFormat(track.file_name)).filter(Boolean));
  const leftOut = new Set(
    entry.package.files
      .map((file) => audioFormat(file.name))
      .filter((format) => format && !playing.has(format)),
  );
  const formats = [...playing].map((format) => format!.toUpperCase()).join(' and ');
  const rest = leftOut.size
    ? ` (${[...leftOut].map((format) => format!.toUpperCase()).join(' and ')} left out)`
    : '';
  return `${tracks.length} ${tracks.length === 1 ? 'track' : 'tracks'}${formats ? ` · ${formats}` : ''}${rest}`;
}

// Where a folder goes, said only when it is not the usual new entry.
export function folderDestination(entry: Package) {
  const target = entry.destination;
  if (target.destination === 'existing')
    return `Added to ${entry.destinationItem?.title || 'an existing entry'}`;
  if (target.destination === 'album_group') return `Grouped as ${target.title || 'one album'}`;
  return '';
}

// What choosing FLAC will do, said only when FLAC is chosen and not every
// folder gets a copy. Folders that cannot get one are imported without it
// (folders that already play as they are need none), so nothing is refused.
// `flacUnavailable` is the server's word that it has no FLAC encoder: then
// no folder gets a copy, and that is the whole story (`noEncoder`).
export function flacOutcome(
  choice: ImportPreparationChoice,
  plans: readonly Plan[],
  flacUnavailable?: string | null,
) {
  if (choice !== 'flac' || !plans.length) return undefined;
  if (flacUnavailable)
    return {
      copies: 0,
      total: plans.length,
      without: plans.map((plan) => plan.default_title || plan.source.package_name),
      reasons: [] as string[],
      unexplained: 0,
      noEncoder: true,
    };
  const without = plans.filter((plan) => !plan.preparation_available);
  if (!without.length) return undefined;
  const reasons = [
    ...new Set(
      without.map((plan) => plan.preparation_reason).filter((reason): reason is string => !!reason),
    ),
  ];
  // Folders with no reason of their own either already play as they are or
  // have nothing to play.
  const unexplained = without.filter((plan) => !plan.preparation_reason).length;
  return {
    copies: plans.length - without.length,
    total: plans.length,
    without: without.map((plan) => plan.default_title || plan.source.package_name),
    reasons,
    unexplained,
    noEncoder: false,
  };
}

// Loads the next slice when it scrolls into view; the button also works alone.
export function ShowMore({ onMore, label }: { onMore: () => void; label: string }) {
  const ref = useRef<HTMLButtonElement>(null);
  const latest = useRef(onMore);
  latest.current = onMore;
  useEffect(() => {
    const element = ref.current;
    if (!element) return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) latest.current();
      },
      { rootMargin: '300px' },
    );
    observer.observe(element);
    return () => observer.disconnect();
  }, [label]);
  return (
    <button ref={ref} onClick={onMore}>
      {label}
    </button>
  );
}
