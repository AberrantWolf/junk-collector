// The one name for the step an import is on. Review rows, Activity and the
// import panel all call these, so the same step never gets two names. The
// words live in `presentation-labels.ts`; this file only picks which step,
// from what the server reports (the import's phase, where its files come
// from, its first task and whether that task runs or waits its turn).
// Nothing here guesses a step or decides that an import needs the person.
import type { components } from '../generated/api';
import { presentationLabel, stepLabel } from './presentation-labels';
type S = components['schemas'];
type Source = S['ImportSourceKind'] | null | undefined;
type Task = Pick<S['IngestWork'], 'kind' | 'state' | 'phase'>;

// Copying the files in is named by where they come from: a browser upload,
// or a copy from a server folder.
const stepKey = (key: string, source: Source) =>
  key === 'staging' && source === 'inbox' ? 'staging_inbox' : key;

// The import's own phase.
export function importPhaseStep(phase: string, source?: Source): string {
  const key = stepKey(phase, source);
  return stepLabel(key)?.doing ?? presentationLabel(key);
}

// A step card in an import's detail, by one rule for every card: what is
// happening while the step runs, that it finished once it succeeded, and
// the step's name (with its state beside it) when it hasn't started, failed,
// was skipped, was cancelled or left something to look at. Card keys that
// name a phase or task use that row of the step table.
const cardKey: Record<string, string> = {
  preservation: 'publishing',
  accuraterip: 'accuraterip_check',
};
export function importStepCard(step: string, state: S['IngestStepState'], source?: Source): string {
  const words = stepLabel(stepKey(cardKey[step] ?? step, source));
  if (words && state === 'active') return words.doing;
  if (words && state === 'succeeded') return words.done;
  return step === 'staging'
    ? presentationLabel(source === 'inbox' ? 'import_staging' : 'upload_files')
    : presentationLabel(step);
}

// An import made by hand whose files are in but whose analysis is not
// running waits for the person to choose Check import; the panel and
// Activity's detail say so instead of naming a step that isn't happening.
export function manualImportStep(phase: string, source: Source, analysisRunning: boolean): string {
  return phase === 'analyzing' && !analysisRunning
    ? presentationLabel('analysis_needed')
    : importPhaseStep(phase, source);
}

// The import's own tasks, and the phase each one carries out.
const importTaskPhase: Record<string, S['ImportPhase']> = {
  import_staging: 'staging',
  import_analysis: 'analyzing',
  import_publication: 'publishing',
};

// The step of an import the server says is still working, from its phase
// and the first task the server lists for it (running before waiting before
// queued). A queued task waits its turn; a task waiting for something (a
// download, the files) says what for.
export function workingImportStep(
  phase: string,
  source: Source,
  task: Task | null | undefined,
): string {
  if (!task) {
    // No task yet: a browser upload arrives with no task, and the save
    // follows the analysis by itself, so it waits its turn.
    if (phase === 'published') return presentationLabel('finalizing');
    if (phase === 'awaiting_review') return stepLabel('publishing')!.waiting;
    if (phase === 'analyzing') return stepLabel('analyzing')!.waiting;
    return importPhaseStep(phase, source);
  }
  const words = stepLabel(stepKey(importTaskPhase[task.kind] ?? task.kind, source));
  if (task.state === 'cancelling') return presentationLabel('cancelling');
  if (task.state === 'queued') return words?.waiting ?? presentationLabel('pending');
  const doing = words?.doing ?? presentationLabel(task.kind, presentationLabel('finalizing'));
  if (task.state === 'waiting')
    return `${doing} · ${presentationLabel(['staging', 'awaiting_source'].includes(task.phase) ? 'awaiting_source' : task.phase, presentationLabel('pending'))}`;
  return doing;
}

// The one status a Review row shows for an import: how it ended, that it
// needs the person (only when the server lists its reasons), or the step
// it is on.
export function importStep(
  summary: Pick<
    S['IngestSummary'],
    'phase' | 'source' | 'outcome' | 'work' | 'capture_revision' | 'upload_stopped' | 'reasons'
  >,
): string {
  // A failure comes first, as in Activity's status; then the server says
  // whether a browser upload stopped or is still arriving.
  if (summary.outcome === 'failed')
    return summary.capture_revision != null ? 'Couldn’t finish' : 'Couldn’t import';
  if (summary.upload_stopped) return presentationLabel('upload_stopped');
  if (summary.outcome === 'cancelled' || summary.phase === 'cancelled')
    return presentationLabel('cancelled');
  if (summary.reasons?.length) return presentationLabel('needs_input');
  if (summary.outcome === 'active')
    return workingImportStep(summary.phase, summary.source, summary.work[0]);
  return presentationLabel(summary.outcome);
}

// The step on an Activity line for an import, by the same rules as Review's
// row: an upload the server says stopped waits for its files, a
// working import names its step and task, and an import made by hand whose
// files are in waits for Check import.
export function activityImportStep(
  entry: Pick<S['WorkEntry'], 'phase' | 'source' | 'task' | 'active' | 'guided' | 'status'>,
): string {
  // An upload the server says needs the person (guided or by hand) stopped.
  if (entry.status === 'needs_input' && entry.phase === 'staging')
    return presentationLabel('upload_stopped');
  if (entry.active) return workingImportStep(entry.phase, entry.source, entry.task);
  return entry.guided
    ? importPhaseStep(entry.phase, entry.source)
    : manualImportStep(entry.phase, entry.source, false);
}

// The ways out a step card offers, in order: only what the server says the
// step allows. Retrying runs it again; skipping is offered for a failed step
// the server counts as optional (making extra formats), and removes what it
// made. The browser never decides on its own that a step can be skipped.
export type StepWayOut = 'retry' | 'skip';
export function stepWaysOut(
  step: Pick<S['IngestStepView'], 'retryable' | 'skippable'>,
): StepWayOut[] {
  return [
    ...(step.retryable ? ['retry' as const] : []),
    ...(step.skippable ? ['skip' as const] : []),
  ];
}
