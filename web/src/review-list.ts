import type {components} from './generated/api';
import type {ReviewReasonView} from './review-reasons';

// The server combines at most this many entries into one album in one request.
export const maxGroupedAlbums=32;

// Whether the open entry is waiting on a grouping decision: one of its
// reasons offers to group it. The entry's own review reasons decide this, so
// an entry opened from a link, another tab or a later list page behaves the
// same as one clicked in the loaded rows. Until those reasons arrive, the
// matching list row (if any) stands in for them.
export function proposesGrouping(reviewReasons:readonly ReviewReasonView[]|undefined,rowReasons:readonly ReviewReasonView[]|undefined=[]):boolean{
 return (reviewReasons??rowReasons??[]).some(reason=>reason.ways_out.some(way=>way.action==='group_album'));
}

type Selected={module:string;collection_id:string};

// Whether "Group as one album" can act on the selection: 2 to 32 entries
// whose type combines entries into one (`combines`, the type registry's
// `albumGroups`), all from one collection.
export function groupingAllowed(selection:readonly Selected[],combines:(module:string)=>boolean):boolean{
 return selection.length>=2&&selection.length<=maxGroupedAlbums
  &&selection.every(item=>combines(item.module))
  &&new Set(selection.map(item=>item.collection_id)).size===1;
}

// Review's three lists: Needs you, Working and Done recently. 'polish' is
// Needs you with "Also show nice-to-haves" switched on, so the switch is kept
// in the address with the tab. Any other value (an old 'all' link) opens
// Needs you.
export type ReviewTab='needs'|'polish'|'progress'|'added';
export function reviewTab(value:string):ReviewTab{return (['needs','polish','progress','added'] as string[]).includes(value)?value as ReviewTab:'needs';}

// Search and reason narrow imports that never became an entry too (by
// folder name and the import's own reason); a catalog wait is about entries
// only, so it hides those imports. The server's counts follow the same rule
// (ReviewCountsQuery).
export function filtersHideImports(filters:{system:string}):boolean{return !!filters.system;}

// The number beside a tab: the rows that list shows under the current
// filters. Needs you counts nice-to-haves only while they are shown.
export function tabCount(list:'needs'|'progress'|'added',current:ReviewTab,counts:components['schemas']['ReviewCounts']):number{
 if(list==='progress')return counts.working;
 if(list==='added')return counts.done_recently;
 return current==='polish'?counts.needs_you_with_polish:counts.needs_you;
}

type ReasonGroup=components['schemas']['ReviewReasonGroup'];
export type ReasonOption={value:string;label:string};
export type OfferedGroup={module:string;label:string;options:ReasonOption[]};

// The reasons the filter offers: each type's own, without setup reasons
// (they have their own notice) and with nice-to-haves only while shown.
// With one type the value is the reason alone; with several, the value also
// names the type ("<type>:<reason>"), since types share reason codes and
// "Video games → No catalog match" must list games only.
export function offeredReasons(groups:readonly ReasonGroup[],polish:boolean):OfferedGroup[]{
 const kept=groups.map(group=>({group,reasons:group.reasons.filter(reason=>reason.level!=='setup'&&(polish||reason.level!=='polish'))})).filter(entry=>entry.reasons.length);
 return kept.map(({group,reasons})=>({module:group.module,label:group.label,options:reasons.map(reason=>({value:kept.length>1?`${group.module}:${reason.code}`:reason.code,label:reason.label}))}));
}

// The reason filter's value split into the type it is for (empty for any
// type) and the reason code the server filters on.
export function splitReason(value:string):{module:string;code:string}{
 const at=value.lastIndexOf(':');
 return at<0?{module:'',code:value}:{module:value.slice(0,at),code:value.slice(at+1)};
}

// Rows with nice-to-haves only: shown after every row that needs you, under
// their own heading.
export function niceToHaveOnly(reasons:readonly ReviewReasonView[]):boolean{return reasons.length>0&&reasons.every(reason=>reason.level==='polish');}

// What narrows Needs you: the collection ('' for all), the search words, the
// reason filter's value (see splitReason), the game catalog a wait is for,
// one batch import, and whether nice-to-haves are shown. Review's list and
// counts and the queue on the entry page all build their requests here, so
// they always ask the server the same question.
export type NeedsFilters={collection:string;search:string;reason:string;system:string;intake:string;polish:boolean};

// The filters as request fields, shared by the list, the counts and the
// import rows.
export function needsFilterParams(filters:Omit<NeedsFilters,'polish'>):URLSearchParams{
 const q=new URLSearchParams();if(filters.collection)q.set('collection_id',filters.collection);if(filters.intake)q.set('intake_id',filters.intake);if(filters.search)q.set('search',filters.search);
 const reason=splitReason(filters.reason);if(reason.code)q.set('reason',reason.code);if(reason.module)q.set('module',reason.module);
 if(filters.system)q.set('setup_system',filters.system);
 return q;
}

// One page of the Needs you entry list: `limit` rows after `cursor`, or,
// with `item`, only that entry if the list holds it.
export function needsEntriesPath(filters:NeedsFilters,cursor:string|null,limit:number,item?:string):string{
 const q=needsFilterParams(filters);if(item)q.set('item_id',item);q.set('limit',String(limit));q.set('needs_attention','true');if(filters.polish)q.set('include_polish','true');if(cursor)q.set('cursor',cursor);
 return `/library-care/metadata?${q}`;
}

// Review's counts under the same filters. Both totals (with and without
// nice-to-haves) come back, so the switch is not sent.
export function needsCountsPath(filters:Omit<NeedsFilters,'polish'>):string{const q=needsFilterParams(filters);return `/review/counts${q.size?'?'+q:''}`;}

// How many entries (not imports that never became one) Needs you lists.
export function needsEntryCount(counts:components['schemas']['ReviewCounts'],polish:boolean):number{return counts.needs_you_entries+(polish?counts.nice_to_haves:0);}
