// The one name for the step an import is on. Review rows, Activity and the
// import panel all call these, so the same step never gets two names. Every
// step comes from what the server reports (the import's phase, where its
// files come from, and the task it is running); nothing here guesses.
import type {components} from './generated/api';
import {presentationLabel} from './presentation-labels';
type S=components['schemas'];

// The import's own phase. Copying the files in is named by where they come
// from: a browser upload, or a copy from a server folder.
export function importPhaseStep(phase:string,source?:S['ImportSourceKind']|null):string{
 return presentationLabel(phase==='staging'&&source==='inbox'?'staging_inbox':phase);
}

// The import's own tasks, and the phase each one carries out.
const importTaskPhase:Record<string,S['ImportPhase']>={import_staging:'staging',import_analysis:'analyzing',import_publication:'publishing'};

// The step of an import that is still working, from its phase and the first
// task the server lists for it (running before waiting before queued). An
// import task names its phase: a guided import waits in "awaiting review"
// while its "save originals" task is queued, and is on that step. After the
// originals are saved, the step is the task (looking up names, making the
// extra format, checking with AccurateRip), named as Activity names tasks.
export function workingImportStep(phase:string,source:S['ImportSourceKind']|null|undefined,task:string|null|undefined):string{
 const own=task?importTaskPhase[task]:undefined;
 if(own)return importPhaseStep(own,source);
 if(phase==='published')return task?presentationLabel(task,presentationLabel('finalizing')):presentationLabel('finalizing');
 return importPhaseStep(phase,source);
}

// The one status a Review row shows for an import: what it waits for, the
// step it is on, or how it ended.
export function importStep(summary:Pick<S['IngestSummary'],'phase'|'source'|'outcome'|'work'|'capture_revision'|'permissions'>):string{
 if(summary.permissions.can_resume_upload)return 'Waiting for files';
 const task=summary.work[0]?.kind;
 if(summary.phase==='awaiting_review'&&!(task&&importTaskPhase[task]))return presentationLabel('awaiting_review');
 if(summary.outcome==='failed')return summary.capture_revision!=null?'Couldn’t finish':'Couldn’t import';
 if(summary.outcome==='active'&&summary.phase!=='cancelled')return workingImportStep(summary.phase,summary.source,task);
 return presentationLabel(summary.outcome);
}
