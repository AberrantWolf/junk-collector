import type { components } from '../generated/api';
import { opusBitrates, profileLabel, type PreparationPreset } from '../shared/audio-profiles';

// What one line of "Extra formats" on the Files tab says and offers. An extra
// format is a FLAC or Opus copy the server made beside the originals. The
// line is worked out from three reads: the saved copies (what exists and its
// size), the format's plan (how many album tracks it covers and how many can
// still be made) and the latest batch for the format (work in flight).

type S = components['schemas'];
type Profile = S['ConversionProfile'];
type Summary = S['SavedFormatSummary'];
type Plan = S['MusicAlbumPreparationPlan'];
type Batch = S['MusicPreparationBatchView'];

export function formatKey(profile: Profile): string {
  return profile.codec === 'flac' ? 'flac' : `opus:${profile.bitrate_kbps}`;
}
export function presetOf(profile: Profile): PreparationPreset {
  return profile.codec === 'flac' ? 'flac' : (String(profile.bitrate_kbps) as PreparationPreset);
}

// The original files each disc makes the format from: the one a person chose
// when a disc has several, else the server's default. A disc with several
// and no choice is `undecided`; nothing is made for it until someone picks.
export function chosenSources(
  plan: Plan,
  chosen: Record<string, string>,
): { sources: string[]; undecided: Plan['discs'] } {
  const sources: string[] = [];
  const undecided: Plan['discs'] = [];
  for (const disc of plan.discs) {
    const pick =
      disc.sources.find((source) => source.source_representation_id === chosen[disc.capture_id]) ??
      disc.sources.find((source) => source.default_selected);
    if (pick) sources.push(pick.source_representation_id);
    else undecided.push(disc);
  }
  return { sources, undecided };
}

export type FormatLine = {
  key: string;
  label: string;
  // Album tracks saved in this format, of the tracks it would cover. Null
  // when the plan could not be read, so no count is claimed.
  made: number | null;
  total: number | null;
  bytes: number;
  // Tracks a batch is making now, and how many of them are done.
  making: { done: number; of: number } | null;
  failed: number;
  // Why the latest batch failed before making any track, if it did.
  admissionError: string | null;
  // Tracks a person stopped before they were made.
  stopped: number;
  // Tracks that can still be made from the chosen originals.
  missing: number;
  // Tracks that can never be made from the chosen originals, with the
  // server's reason for each group (for example a 32-bit float WAV can't
  // become FLAC). Shown so a partly made format says why.
  unavailable: { reason: string; tracks: number[] }[];
  canFinish: boolean;
  canRemove: boolean;
  canCancel: boolean;
  canRetry: boolean;
};

// A batch still at work: tracks queued or running, or the batch itself not
// yet planned (its tracks are listed once the server admits it).
export function activeBatch(batch: Batch): boolean {
  return (
    batch.queued > 0 ||
    batch.running > 0 ||
    ['queued', 'running', 'cancel_requested'].includes(batch.admission_state)
  );
}

// A finished batch left something to retry: tracks that failed or were
// stopped, or the batch itself failed before any track was planned (its
// admission error says why).
function unfinished(batch: Batch): boolean {
  return (
    batch.failed + batch.cancelled > 0 ||
    (batch.admission_state === 'failed' && !!batch.admission_error)
  );
}

// Formats with work to show even before a copy is saved: the newest batch
// is still at work, or ended with tracks a person can retry.
export function batchFormats(batches: Batch[]): Profile[] {
  return [...latestBatches(batches).values()]
    .filter((batch) => activeBatch(batch) || (batch.can_retry && unfinished(batch)))
    .map((batch) => batch.profile);
}

// Whether a line has anything to show: a saved copy, work at hand or a retry.
export function lineShown(line: FormatLine): boolean {
  return line.canRemove || !!line.making || line.canRetry;
}

// The newest batch for each format.
export function latestBatches(batches: Batch[]): Map<string, Batch> {
  const latest = new Map<string, Batch>();
  for (const batch of batches) {
    const key = formatKey(batch.profile);
    const seen = latest.get(key);
    if (!seen || seen.created_at < batch.created_at) latest.set(key, batch);
  }
  return latest;
}

export function formatLine(
  profile: Profile,
  summary: Summary | undefined,
  plan: Plan | undefined,
  batch: Batch | undefined,
  chosen: Record<string, string>,
): FormatLine {
  const picked = plan ? chosenSources(plan, chosen).sources : [];
  const sources = plan
    ? plan.discs.flatMap((disc) =>
        disc.sources.filter((source) => picked.includes(source.source_representation_id)),
      )
    : [];
  const made = plan ? sources.reduce((sum, source) => sum + source.already_available, 0) : null;
  const total = plan ? sources.reduce((sum, source) => sum + source.track_count, 0) : null;
  const preparing = sources.reduce((sum, source) => sum + source.preparing, 0);
  const missing = sources.reduce((sum, source) => sum + source.eligible, 0);
  const unavailable: FormatLine['unavailable'] = [];
  for (const group of sources.flatMap((source) => source.unavailable)) {
    const seen = unavailable.find((value) => value.reason === group.reason);
    if (seen) seen.tracks.push(...group.track_positions);
    else unavailable.push({ reason: group.reason, tracks: [...group.track_positions] });
  }
  const active = !!batch && activeBatch(batch);
  const making = active
    ? {
        done: batch!.members.filter(
          (member) => member.state === 'succeeded' || member.state === 'already_available',
        ).length,
        of: batch!.members.length || (total ?? 0),
      }
    : preparing > 0
      ? { done: 0, of: preparing }
      : null;
  return {
    key: formatKey(profile),
    label: profileLabel(profile),
    made,
    total,
    bytes: summary?.bytes ?? 0,
    making,
    failed: !active && batch ? batch.failed : 0,
    admissionError:
      (!active && batch?.admission_state === 'failed' && batch.admission_error) || null,
    stopped: !active && batch ? batch.cancelled : 0,
    missing,
    unavailable,
    canFinish: !making && !!plan?.can_submit && missing > 0,
    canRemove: !!summary && summary.captures.length > 0,
    canCancel: active && batch!.can_cancel,
    canRetry: !active && !!batch?.can_retry && unfinished(batch),
  };
}

// Tracks a new format would make for the whole album; 0 when every track
// already has it, for example FLAC for an album whose originals are FLAC.
export function addable(plan: Plan, chosen: Record<string, string>): number {
  const picked = chosenSources(plan, chosen).sources;
  return plan.discs
    .flatMap((disc) => disc.sources)
    .filter((source) => picked.includes(source.source_representation_id))
    .reduce((sum, source) => sum + source.eligible, 0);
}

// Formats a person can still add: FLAC and each Opus bitrate not saved yet.
export function addChoices(existing: Set<string>): { preset: PreparationPreset; label: string }[] {
  const all: PreparationPreset[] = [
    'flac',
    ...opusBitrates.map((rate) => String(rate) as PreparationPreset),
  ];
  return all
    .filter((preset) => !existing.has(preset === 'flac' ? 'flac' : `opus:${preset}`))
    .map((preset) => ({ preset, label: preset === 'flac' ? 'FLAC' : `Opus ${preset} kbps` }));
}
