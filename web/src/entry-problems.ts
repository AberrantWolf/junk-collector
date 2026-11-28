import type {components} from './generated/api';
import type {EntryTab} from './entry-tab';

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
 // This entry in Review, where grouping with other entries is decided.
 |{kind:'review'}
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
  case 'group_album':case 'keep_separate':return {kind:'review'};
  default:{
   // A way out a collection type adds is fixed in its Settings section.
   const place=context.settings.find(value=>value.fixes.includes(action));
   return place?.allowed?{kind:'settings',section:place.section}:undefined;
  }
 }
}
