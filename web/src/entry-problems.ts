import type {components} from './generated/api';
import type {EntryTab} from './entry-tab';
import type {CollectionTypeParts,SettingsRequirement} from './collection-types';

// What each button in the entry page's problem strip does. The server sends
// each reason with its ways out; this decides, for one way out, either the
// fix the strip performs itself or the exact place on the page (or
// elsewhere) where the person makes it. A way out with nothing that works
// here gets no button. Nothing here names a reason or a collection type.

type ReviewReasonView=components['schemas']['ReviewReasonView'];
type ReviewAction=components['schemas']['ReviewAction'];

export type ProblemFix=
 // Done by the strip: accept the reason as it is, retry the failed work,
 // check the saved files again, or discard one stopped import.
 |{kind:'accept'}
 |{kind:'retry';job?:string;import?:string}
 |{kind:'verify'}
 |{kind:'discard';import:string}
 // The page menu's "Remove or delete" dialog, with its own confirmation.
 |{kind:'remove'}
 // A section of a tab, by element id; `fallback` when the first is absent.
 |{kind:'place';tab:EntryTab;section:string;fallback?:string}
 // The Overview with "Edit tracks" turned on.
 |{kind:'tracks'}
 // The import's own page in Activity (`work` is its work link).
 |{kind:'work';work:string}
 // A Settings section of the entry's collection.
 |{kind:'settings';section:string};

// A Settings section a collection type offers, with the ways out it is the
// place for and whether this person may open it.
export type FixSettings={section:string;fixes:readonly string[];allowed:boolean};
export type FixContext={
 // The entry has a track list on its Overview that "Edit tracks" can open.
 tracks:boolean;
 settings:FixSettings[];
};

// The Settings sections a collection type offers as fixes, with whether
// this person may open each (by the role it needs).
export function fixSettings(type:Pick<CollectionTypeParts,'key'|'components'>,allowed:(requires:SettingsRequirement)=>boolean):FixSettings[]{
 return (type.components.settings||[]).map(value=>({section:`${type.key}/${value.id}`,fixes:value.fixes||[],allowed:allowed(value.requires)}));
}

const identity=(section:string,fallback?:string):ProblemFix=>({kind:'place',tab:'identity',section,fallback});

export function problemFix(reason:Pick<ReviewReasonView,'job_id'|'import_id'>,action:ReviewAction,context:FixContext):ProblemFix|undefined{
 const job=reason.job_id||undefined;const stopped=reason.import_id||undefined;
 const work=stopped?{kind:'work',work:`import:${stopped}`} as const:undefined;
 switch(action){
  case 'accept_as_is':case 'keep_files_only':return {kind:'accept'};
  case 'retry':return stopped?{kind:'retry',import:stopped,job}:job?{kind:'retry',job}:undefined;
  case 'discard_import':return stopped?{kind:'discard',import:stopped}:undefined;
  case 'delete':return {kind:'remove'};
  case 'choose_match':return identity('fix-match');
  // Search is offered where the type has one; otherwise the match list.
  case 'search':return identity('fix-search','fix-match');
  case 'name_it':case 'use_match_name':return identity('fix-name');
  case 'add_cover':return identity('fix-cover');
  case 'edit_tracks':case 'number_discs':return context.tracks?{kind:'tracks'}:undefined;
  case 'extra_formats':return {kind:'place',tab:'files',section:'entry-extra-formats'};
  // Checking the saved files against their hashes is one request.
  case 'verify_files':return {kind:'verify'};
  // Other checks (AccurateRip) have their "Check now" on each import.
  case 'check_again':return {kind:'place',tab:'files',section:'entry-imports'};
  case 'open_import':return work??{kind:'place',tab:'files',section:'entry-imports'};
  // Choosing files again, or the main file, happens on the import's page.
  case 'resume_upload':case 'choose_main_file':return work;
  // Grouping with other entries is decided in Identity's grouping section.
  case 'group_album':case 'keep_separate':return identity('fix-group');
  default:{
   // A way out a collection type adds is fixed in its Settings section.
   const place=context.settings.find(value=>value.fixes.includes(action));
   return place?.allowed?{kind:'settings',section:place.section}:undefined;
  }
 }
}

// Fixes the strip (or a Review row) performs itself, rather than opening a
// place.
export type ActingFix=Extract<ProblemFix,{kind:'accept'|'retry'|'verify'|'discard'}>;
export function actsHere(fix:ProblemFix):fix is ActingFix{return fix.kind==='accept'||fix.kind==='retry'||fix.kind==='verify'||fix.kind==='discard';}

// What to ask before a fix that deletes something; undefined when the fix
// needs no question (Remove or delete has its own dialog). `entry`: the
// import belongs to an entry, which stays.
export function fixConfirmation(fix:ProblemFix,entry:boolean):string|undefined{
 if(fix.kind!=='discard')return undefined;
 return entry?'Discard this import? Its imported files are deleted. The rest of the entry stays.':'Discard this import? Its imported files are deleted.';
}

// What a Review row's button does for one way out. A row offers only fixes
// done in one step: the ones the strip performs itself, uploading a cover
// (the file picker), the Remove or delete dialog, and places outside the
// entry (a Settings section, the import's own page). Every other way out is
// a place on the entry, which opening the row reaches, so it has no button.
// An import with no entry offers only what acts on the import.
export type RowFix=ActingFix|{kind:'cover'}|Extract<ProblemFix,{kind:'remove'|'settings'|'work'}>;
export function rowFix(fix:ProblemFix|undefined,entry:boolean):RowFix|undefined{
 if(!fix)return undefined;
 if(!entry)return fix.kind==='retry'&&fix.import||fix.kind==='discard'?fix:undefined;
 if(actsHere(fix)||fix.kind==='remove'||fix.kind==='settings'||fix.kind==='work')return fix;
 if(fix.kind==='place'&&fix.section==='fix-cover')return {kind:'cover'};
 return undefined;
}

// The buttons of one Review row: the ways out of its first reason (the one
// its first chip names) that the row can do. Rows with none have no button.
export function rowFixes<R extends Pick<ReviewReasonView,'job_id'|'import_id'|'ways_out'>>(reasons:readonly R[],context:FixContext,entry:boolean){
 const reason=reasons[0];if(!reason)return [];
 return reason.ways_out.flatMap(way=>{const fix=rowFix(problemFix(reason,way.action,context),entry);return fix?[{reason,label:way.label,action:way.action,fix}]:[];});
}

// Where opening an entry from a Review row lands: the place on the entry
// page where its first reason (the one its first chip names) is fixed. A
// reason fixed in one step, or by editing tracks, is fixed from the problem
// strip at the top, so it lands on Overview.
export type EntryPlace={tab:EntryTab;section?:string;fallback?:string};
export function openingPlace(reasons:readonly Pick<ReviewReasonView,'job_id'|'import_id'|'ways_out'>[],context:FixContext):EntryPlace{
 const reason=reasons[0];
 for(const way of reason?.ways_out??[]){const fix=problemFix(reason,way.action,context);if(fix?.kind==='place')return {tab:fix.tab,section:fix.section,fallback:fix.fallback};}
 return {tab:'overview'};
}

// What the strip says from the entry's review: its reasons with their ways
// out, the album's own sentence when the server says no reason covers it,
// and how soon to read again while the server says the reasons known once
// the tracks are read aren't known yet. The server decides all three.
export const pendingRereadMs=4000;
type StripReview={review_reasons:ReviewReasonView[];album_playback_note?:string|null;track_reasons_pending:boolean};
export function stripContent(review:StripReview|undefined){
 return {reasons:review?.review_reasons??[],note:review?.album_playback_note||undefined,rereadAfter:review?.track_reasons_pending?pendingRereadMs:undefined};
}
