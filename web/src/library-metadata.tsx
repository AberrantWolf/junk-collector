import React,{useEffect,useRef,useState,api,isApiRequestError,requestErrorMessage,retainUnchanged,collectionType} from '@collector/runtime';
import {useBrowseScrollRestore,type BrowseRestore} from './browse-scroll-restore';
import type {components} from './generated/api';
import MetadataReview from './metadata-review';
import GuidedIngest from './guided-ingest';
import IngestStatus from './ingest-status';
import {presentationLabel} from './presentation-labels';
import {plainAccept,type ReviewReasonView} from './review-reasons';
import BulkReview from './bulk-library-review';
import AlbumGrouping,{GroupUndo} from './album-grouping';
import {bytes} from './work-progress';
import {filtersHideImports,groupingAllowed,maxGroupedAlbums,niceToHaveOnly,offeredReasons,proposesGrouping,reviewTab,splitReason,tabCount,type OfferedGroup} from './review-list';
import {RemoveEntryDialog} from './remove-entry';
import ReviewRowFixes from './review-row-fixes';
import {fixSettings,type FixContext} from './entry-problems';
type S=components['schemas'];
type Item=S['PresentedItem'];
type Row=S['MetadataCareEntry'];
type Ingest=S['IngestSummary'];
type Counts=S['ReviewCounts'];
type Page<T>={items:T[];next_cursor:string|null};
const shownTabs=['needs','progress','added'] as const;
type ReasonGroup=S['ReviewReasonGroup'];
function toRow(item:Item):Row{const art=item.assets.find(a=>a.id===item.primary_artwork);return {id:item.id,collection_id:item.collection_id,title:item.title,subtitle:item.subtitle,module:item.domain.module,artwork:art?{id:art.id,revision:art.revision,alt_text:art.alt_text}:null,summary_state:'ready',metadata_provisional:item.effective_metadata.title.source.source==='provisional',metadata_tentative:item.effective_metadata.resolution==='tentative',matching:null,reasons:[]};}
// Whether a type combines several entries into one (the registry's albumGroups).
const combinesEntries=(module:string)=>!!collectionType(module).albumGroups;
export type Props={restore:BrowseRestore;navigationRevision:number;userId:string;collection:string;search:string;itemId:string;ingestId:string;intake:string;tab:string;reason:string;system:string;batchId:string;groupIds:string;onBatch:(id:string)=>void;onLibrary:(item:Item)=>void;onOpenEntry:(item:string,collection:string)=>void;onOpenFormats:(item:string,collection:string)=>void;onQuery:(change:{reason?:string;system?:string;tab?:string;intake?:string;item?:string;ingest?:string;group?:string},replace?:boolean)=>void;onChanged:(item:Item)=>void;onCounts?:(counts:Counts)=>void;onSessionExpired:()=>void;
 // For row buttons that lead out of Review: a Settings section of a
 // collection, and one import's page in Activity (`work` is its work link).
 // Without them those buttons are left out.
 canAdminister?:boolean;onOpenSettings?:(section:string,collection:string)=>void;onOpenWork?:(work:string)=>void};
function Cover({item}:{item:Item|Row}){const row='assets' in item?toRow(item):item;return row.artwork?<img loading="lazy" src={`/api/v1/collections/${row.collection_id}/assets/${row.artwork.id}/thumbnail?revision=${row.artwork.revision}`} alt={row.artwork.alt_text||`${row.title} cover`}/>:<span className="care-cover-empty" aria-label="No artwork">◇</span>;}

// Loads a cursor-paged list and keeps loading as the end of the list scrolls
// into view, so nothing hides behind a button. Polling refreshes the rows
// already shown without losing the reader's place.
function usePagedList<T>(key:string,path:(cursor:string|null)=>string,poll:number|((items:T[])=>number),onError:(error:unknown)=>void){
 const [items,setItems]=useState<T[]>([]),[cursor,setCursor]=useState<string|null>(null),[loading,setLoading]=useState(true),[pages,setPages]=useState(1),[version,setVersion]=useState(0);
 const fail=useRef(onError);fail.current=onError;
 const latestItems=useRef<T[]>([]);latestItems.current=items;
 const delay=()=>typeof poll==='function'?poll(latestItems.current):poll;
 useEffect(()=>{setItems([]);setCursor(null);setPages(1);},[key]);
 useEffect(()=>{if(key==='off'){setLoading(false);return;}const controller=new AbortController();let timer:ReturnType<typeof setTimeout>|undefined;
  // A catalog that changed or was busy mid-read is read again once at once,
  // rather than showing an error for a normal concurrent update.
  async function read(cursor:string|null,retried=false):Promise<Page<T>>{try{return await api<Page<T>>(path(cursor),{signal:controller.signal});}catch(error){if(!retried&&isApiRequestError(error)&&['revision_conflict','catalog_busy'].includes(error.code))return read(cursor,true);throw error;}}
  // Background refreshes keep the list as it is; only new reads show loading.
  async function load(background=false){if(!background)setLoading(true);try{const rows:T[]=[];let next:string|null=null;for(let n=0;n<pages;n++){const page:Page<T>=await read(next);rows.push(...page.items);next=page.next_cursor;if(!next)break;}
   if(controller.signal.aborted)return;latestItems.current=rows;setItems(current=>retainUnchanged(current,rows));setCursor(next);}
  catch(error){if(!controller.signal.aborted)fail.current(error);}
  finally{if(!controller.signal.aborted){setLoading(false);const wait=delay();if(wait)timer=setTimeout(()=>void load(true),wait);}}}
  void load();return()=>{controller.abort();if(timer)clearTimeout(timer);};
 },[key,pages,version]);
 return {items,more:!!cursor,loading,loadMore:()=>{if(cursor)setPages(value=>value+1);},reload:()=>setVersion(value=>value+1)};
}

function AutoMore({more,loading,onMore,shown,label}:{more:boolean;loading:boolean;onMore:()=>void;shown:number;label:string}){
 const sentinel=useRef<HTMLDivElement>(null);const latest=useRef(onMore);latest.current=onMore;
 useEffect(()=>{const element=sentinel.current;if(!element||!more||loading)return;const observer=new IntersectionObserver(entries=>{if(entries.some(entry=>entry.isIntersecting))latest.current();},{rootMargin:'400px'});observer.observe(element);return()=>observer.disconnect();},[more,loading]);
 return <div ref={sentinel} className="auto-more">{more?<button disabled={loading} onClick={onMore}>{loading?`Loading more ${label}…`:`Show more ${label}`}</button>:shown>0&&<small className="muted">All {shown} {label} shown</small>}</div>;
}

// The reason filter offers each collection type's own reasons, one group per
// type when several collections are shown (see offeredReasons).
function ReasonFilter({offered,value,onChange}:{offered:OfferedGroup[];value:string;onChange:(value:string)=>void}){
 const options=(group:OfferedGroup)=>group.options.map(option=><option value={option.value} key={option.value}>{option.label}</option>);
 return <label>Reason<select aria-label="Reason" value={value} onChange={event=>onChange(event.target.value)}><option value="">Any reason</option>{offered.length===1?options(offered[0]):offered.map(group=><optgroup key={group.module} label={group.label}>{options(group)}</optgroup>)}</select></label>;
}

function ReasonChips({reasons}:{reasons:ReviewReasonView[]}){
 return <span className="reason-chips">{reasons.map(reason=><span key={reason.code} className={`reason-chip level-${reason.level}`} title={reason.sentence}>{reason.label}</span>)}</span>;
}

// A row still being identified or updated shows that instead of its reasons.
const identifying=(row:Row)=>!!row.matching&&['queued','running','cancel_requested'].includes(row.matching.state);
const settling=(row:Row)=>identifying(row)||row.summary_state!=='ready';

function ingestState(summary:Ingest){
 if(summary.permissions.can_resume_upload)return 'Waiting for files';
 if(summary.phase==='staging')return 'Saving originals';
 if(summary.phase==='analyzing'||summary.phase==='publishing')return 'Saving originals';
 if(summary.phase==='awaiting_review')return 'Needs a choice';
 if(summary.outcome==='failed')return summary.capture_revision!=null?'Couldn’t finish':'Couldn’t import';
 if(summary.phase==='published'&&summary.outcome==='active')return 'Identifying';
 return presentationLabel(summary.outcome);
}

function IngestRow({summary,selected,onOpen,action}:{summary:Ingest;selected:boolean;onOpen:()=>void;action?:React.ReactNode}){
 return <div className={`review-row ${selected?'selected':''}`}><button className="review-row-main" onClick={onOpen}><span className="care-cover-empty" aria-hidden="true">⇣</span><span className="row-text"><strong>{summary.package_name}</strong><small>{ingestState(summary)} · {summary.file_count} {summary.file_count===1?'file':'files'} · {bytes(summary.total_bytes)}{summary.capture_revision!=null?' · originals saved ✓':''}</small><IngestStatus summary={summary}/></span></button>{action}</div>;
}

// Finds the import an entry came from, so its steps can be shown in the panel.
function ImportDetails({item,collection,onChanged,onSessionExpired}:{item:Item;collection:string;onChanged:(item:Item)=>void;onSessionExpired:()=>void}){
 const [imports,setImports]=useState<string[]>([]),[busy,setBusy]=useState(false),[error,setError]=useState('');
 useEffect(()=>{const controller=new AbortController();api<Page<S['WorkEntry']>>(`/work?item_id=${item.id}&limit=20`,{signal:controller.signal}).then(page=>setImports(page.items.flatMap(entry=>entry.target.kind==='import'?[entry.target.id]:[]))).catch(e=>{if(controller.signal.aborted)return;if(isApiRequestError(e)&&e.code==='unauthenticated')onSessionExpired();else setError(requestErrorMessage(e));});return()=>controller.abort();},[item.id]);
 if(!imports.length&&!error)return null;
 return <details id="fix-import" className="review-import-details"><summary>Import details ({imports.length})</summary>{error&&<p role="alert">{error}</p>}{imports.map(id=><GuidedIngest key={id} initialImportId={id} collectionId={collection} busy={busy} setBusy={setBusy} onPublished={onChanged} onError={e=>setError(requestErrorMessage(e))}/>)}</details>;
}

export default function Review({restore,navigationRevision,userId,collection,search,itemId,ingestId,intake,tab:tabParam,reason,system,batchId,groupIds,onBatch,onLibrary,onOpenEntry,onOpenFormats,onQuery,onChanged,onCounts,onSessionExpired,canAdminister,onOpenSettings,onOpenWork}:Props){
 const tab=reviewTab(tabParam);
 const needsTab=tab==='needs'||tab==='polish';const polish=tab==='polish';
 const hideImports=filtersHideImports({system});const narrowed=!!search||!!reason||!!system;
 // A reason chosen across collections names its type too.
 const reasonFilter=splitReason(reason);
 const reasonParams=(q:URLSearchParams)=>{if(reasonFilter.code)q.set('reason',reasonFilter.code);if(reasonFilter.module)q.set('module',reasonFilter.module);};
 // Leaving the panel asks before dropping an unsaved edit or pausing an upload.
 function leave(action:()=>void){const panel=document.querySelector('.care-review');if(panel?.querySelector('[data-uploading="true"]')&&!window.confirm('Pause this upload and leave? To resume, select the same files again.'))return;if(!panel?.querySelector('[data-uploading="true"]')&&(panel?.matches('[data-unsaved="true"]')||panel?.querySelector('[data-unsaved="true"]'))&&!window.confirm('Discard unsaved changes and leave?'))return;action();}
 const [error,setError]=useState('');const [busy,setBusy]=useState(false);const [selected,setSelected]=useState<Item>();const [reviewReasons,setReviewReasons]=useState<{id:string;reasons:ReviewReasonView[]}>();const [removal,setRemoval]=useState<Item>();const [removalNotice,setRemovalNotice]=useState<{text:string;removed?:Item}>();const [detailError,setDetailError]=useState('');
 const [counts,setCounts]=useState<Counts>();const [selection,setSelection]=useState<Row[]>([]);const [all,setAll]=useState<S['MetadataCareQuery']>();const [exclusions,setExclusions]=useState<string[]>([]);const [groupItems,setGroupItems]=useState<Item[]>([]);const [grouping,setGrouping]=useState(false);const [revision,setRevision]=useState(0);const [countReads,setCountReads]=useState(0);
 function fail(e:unknown){if(isApiRequestError(e)&&e.code==='unauthenticated')onSessionExpired();else setError(requestErrorMessage(e));}
 // The collection's type decides which reasons can be filtered by.
 const [reasonGroups,setReasonGroups]=useState<{key:string;groups:ReasonGroup[]}>();
 const reasonKey=JSON.stringify([userId,collection]);
 useEffect(()=>{setReasonGroups(undefined);const controller=new AbortController();api<ReasonGroup[]>(`/review/reasons${collection?`?collection_id=${encodeURIComponent(collection)}`:''}`,{signal:controller.signal}).then(groups=>setReasonGroups({key:reasonKey,groups})).catch(e=>{if(!controller.signal.aborted)fail(e);});return()=>controller.abort();},[userId,collection]);
 const scope=new URLSearchParams();if(collection)scope.set('collection_id',collection);
 const entryQuery=(cursor:string|null)=>{const q=new URLSearchParams(scope);q.set('limit','50');if(search)q.set('search',search);reasonParams(q);if(system)q.set('setup_system',system);if(intake)q.set('intake_id',intake);q.set('needs_attention','true');if(polish)q.set('include_polish','true');if(cursor)q.set('cursor',cursor);return `/library-care/metadata?${q}`;};
 const ingestQuery=(status:'active'|'attention'|'added')=>(cursor:string|null)=>{const q=new URLSearchParams(scope);q.set('status',status);q.set('limit','50');if(intake)q.set('intake_id',intake);if(status==='attention'){if(search)q.set('search',search);reasonParams(q);}if(cursor)q.set('cursor',cursor);return `/ingests?${q}`;};
 const entryKey=JSON.stringify([userId,collection,search,reason,system,tab,intake,revision]);
 // Rows still updating or being identified refresh quickly; settled lists slowly.
 const entries=usePagedList<Row>(needsTab?entryKey:'off',entryQuery,rows=>rows.some(row=>row.summary_state!=='ready'||row.matching&&['queued','running','cancel_requested'].includes(row.matching.state))?2000:10000,fail);
 useEffect(()=>{setAll(undefined);setExclusions([]);},[entryKey]);
 // A selection belongs to the list it was made in; leaving that list drops it.
 useEffect(()=>{if(!groupIds)setSelection([]);},[userId,collection,search,reason,system,tab]);
 const problems=usePagedList<Ingest>(needsTab&&!hideImports?JSON.stringify([userId,collection,intake,search,reason,'attention',revision]):'off',ingestQuery('attention'),5000,fail);
 const running=usePagedList<Ingest>(tab==='progress'?JSON.stringify([userId,collection,intake,'active',revision]):'off',ingestQuery('active'),2000,fail);
 // Done recently lists entries: a grouped album is one row,
 // and an entry that needs you is under Needs you only. It is what a finished
 // import's summary on Add counts as added.
 const doneQuery=(cursor:string|null)=>{const q=new URLSearchParams(scope);q.set('limit','50');if(intake)q.set('intake_id',intake);if(cursor)q.set('cursor',cursor);return `/review/done?${q}`;};
 const added=usePagedList<S['ReviewDoneEntry']>(tab==='added'?JSON.stringify([userId,collection,intake,'done',revision]):'off',doneQuery,10000,fail);
 useEffect(()=>{const controller=new AbortController();let timer:ReturnType<typeof setTimeout>;async function load(){try{const query=new URLSearchParams(scope);if(intake)query.set('intake_id',intake);if(search)query.set('search',search);reasonParams(query);if(system)query.set('setup_system',system);const value=await api<Counts>(`/review/counts?${query}`,{signal:controller.signal});if(controller.signal.aborted)return;setCounts(current=>retainUnchanged(current,value));
   // The sidebar badge counts everything in the collection, so filtered
   // counts are not passed up.
   if(!intake&&!narrowed)onCounts?.(value);}catch(e){if(!controller.signal.aborted)fail(e);}if(!controller.signal.aborted)timer=setTimeout(()=>void load(),5000);}void load();return()=>{controller.abort();clearTimeout(timer);};},[userId,collection,intake,search,reason,system,revision,countReads]);
 const offered=reasonGroups?.key===reasonKey?offeredReasons(reasonGroups.groups,polish):undefined;
 // A reason the filter no longer offers (the switch was turned off, or the
 // collection changed) is dropped, so the list and the select always agree.
 useEffect(()=>{if(reason&&offered&&!offered.some(group=>group.options.some(option=>option.value===reason)))onQuery({reason:'',item:''},true);},[reason,offered&&JSON.stringify(offered)]);
 useEffect(()=>{if(!groupIds){setGrouping(false);setGroupItems([]);return;}setGroupItems([]);const controller=new AbortController();const ids=groupIds.split(',');if(ids.length<2||ids.length>maxGroupedAlbums){setError(`Choose 2 to ${maxGroupedAlbums} albums to group.`);return;}Promise.all(ids.map((id,index)=>api<Item>(`/items/${encodeURIComponent(id)}`,{signal:controller.signal,operation:`Load grouping entry ${index+1}`}))).then(items=>{if(!controller.signal.aborted){setSelection(items.map(toRow));setGroupItems(items);setGrouping(true);}}).catch(e=>{if(!controller.signal.aborted)fail(e);});return()=>controller.abort();},[groupIds]);
 useEffect(()=>{setSelected(undefined);setDetailError('');if(!itemId)return;const controller=new AbortController();
  api<Item>(`/items/${itemId}`,{signal:controller.signal}).then(item=>{if(collection&&item.collection_id!==collection){setDetailError('This entry is outside the selected collection.');return;}if(item.merged_into){onQuery({item:item.merged_into},true);return;}setSelected(item);}).catch(e=>{if(controller.signal.aborted)return;if(isApiRequestError(e)&&e.code==='unauthenticated')onSessionExpired();else setDetailError(requestErrorMessage(e));});
  return()=>controller.abort();},[itemId,collection,revision]);
 useEffect(()=>{if(itemId||ingestId)document.querySelector<HTMLElement>('.care-review')?.focus({preventScroll:true});},[itemId,ingestId,selected?.id]);
 // Returning to the list restores its scroll position and focuses the row
 // that was open, through the app's shared navigation restore.
 useBrowseScrollRestore(restore,!itemId&&!ingestId&&!entries.loading&&entries.items.length>0,navigationRevision,true);
 async function previewBulk(){setBusy(true);setError('');try{const result=await api<S['BulkLibrarySummary']>('/bulk-library/preview',{method:'POST',body:JSON.stringify({kind:'metadata',selection:all?{selection:'all_matching',query:all,exclusions}:{selection:'explicit',items:selection.map(i=>i.id)},sources:{}})});onBatch(result.id);}catch(e){fail(e);}finally{setBusy(false);}}
 // Accepting needs each entry's current review state, so it is read first;
 // an entry that changed meanwhile keeps its reasons.
 async function acceptSelected(){setBusy(true);setError('');let accepted=0;try{for(const row of selection){const review=await api<S['MetadataReviewView']>(`/items/${row.id}/metadata`);let revisionNow=review.revision;for(const value of review.review_reasons.filter(reason=>plainAccept(reason))){const next=await api<S['MetadataReviewView']>(`/items/${row.id}/metadata`,{method:'PUT',body:JSON.stringify({expected_revision:revisionNow,change:{change:'accept_review',reason:value.code,state:review.review_state}})});revisionNow=next.revision;accepted++;}}setSelection([]);setRevision(v=>v+1);setError(accepted?'':'Nothing selected can be accepted as is; those reasons need a fix.');}catch(e){fail(e);}finally{setBusy(false);}}
 const visible=needsTab?entries.items:[];
 const position=visible.findIndex(row=>row.id===itemId);
 const next=position>=0?visible[position+1]:undefined;
 // Put focus back on the row that was open once the list shows again.
 function focusRow(id:string){const started=performance.now();const attempt=()=>{const row=document.querySelector<HTMLElement>(`.review-workspace [data-item-id="${CSS.escape(id)}"]`);if(row&&row.offsetParent){row.focus({preventScroll:true});if(document.activeElement===row)return;}if(performance.now()-started<1000)requestAnimationFrame(attempt);};requestAnimationFrame(attempt);}
 const openEntry=(row:Row)=>leave(()=>{setGrouping(false);onQuery({item:row.id,ingest:''});});
 const label=(value:typeof shownTabs[number])=>value==='progress'?'Working':value==='added'?'Done recently':'Needs you';
 const filtersOn=narrowed||!!intake;
 const panelOpen=!!itemId||!!ingestId||grouping||!!batchId;
 // Row buttons: the same fixes the entry page's problem strip makes. After
 // one goes through, the rows and counts read again at once, keeping the
 // reader's place.
 const fixContext=(module:string):FixContext=>({tracks:false,settings:onOpenSettings?fixSettings(collectionType(module),requires=>requires==='administer'?!!canAdminister:requires==='curate'):[]});
 const rowDone=()=>{entries.reload();problems.reload();setCountReads(value=>value+1);};
 async function removeFromRow(id:string){try{setRemoval(await api<Item>(`/items/${encodeURIComponent(id)}`));}catch(e){fail(e);}}
 const rowFixes=(reasons:readonly ReviewReasonView[],module:string,collectionId:string,entry?:{id:string;collection_id:string;title:string})=><ReviewRowFixes reasons={reasons} entry={entry} context={fixContext(module)} onRemove={id=>void removeFromRow(id)} onOpenSettings={section=>leave(()=>onOpenSettings?.(section,collectionId))} onOpenWork={onOpenWork&&(work=>leave(()=>onOpenWork(work)))} onDone={rowDone} onSessionExpired={onSessionExpired}/>;
 return <section className={`care-workspace review-workspace ${panelOpen?'care-review-open':''}`} aria-label="Review workspace"><nav className="review-tabs" aria-label="Review lists">{shownTabs.map(value=>{const current=value==='needs'?needsTab:tab===value;const n=counts&&tabCount(value,tab,counts);return <button key={value} aria-current={current?'page':undefined} onClick={()=>leave(()=>onQuery({tab:value==='needs'&&polish?'polish':value,item:'',ingest:''}))}>{label(value)}{n!==undefined&&<span className="review-tab-count">{n}</span>}</button>;})}</nav><div className="care-list">
  
  {!!counts?.setup_systems.length&&<section className="notice review-setup" aria-label="Waiting for game catalogs"><p>{counts.setup} {counts.setup===1?'game is':'games are'} waiting for a game catalog. Each system is a separate catalog download in Settings → This collection → Game catalogs; entries are checked again automatically once one is activated.</p><ul>{counts.setup_systems.map(group=><li key={group.key}><strong>{group.systems.length?group.systems.join(' or '):'System not detected'}</strong> · {group.entries} {group.entries===1?'entry':'entries'} <button aria-current={system===group.key?'true':undefined} onClick={()=>leave(()=>onQuery({tab:polish?'polish':'needs',reason:'',system:group.key,item:'',ingest:''}))}>Show</button></li>)}</ul>{system&&<button onClick={()=>onQuery({system:'',item:''})}>Show every system</button>}</section>}
  {intake&&<p className="notice">Showing one import only: every list and count on this page. <button onClick={()=>onQuery({intake:''})}>Show all imports</button></p>}
  {needsTab&&<div className="care-filters"><ReasonFilter offered={offered??[]} value={reason} onChange={value=>onQuery({reason:value,item:''})}/><label className="review-polish-switch"><input type="checkbox" role="switch" checked={polish} onChange={event=>leave(()=>onQuery({tab:event.target.checked?'polish':'needs',item:''}))}/>Also show nice-to-haves{counts?` (${counts.nice_to_haves})`:''}</label></div>}
  {error&&<p role="alert" className="notice error">{error}</p>}
  {needsTab&&<section className="review-group" aria-label="Needs you">
   {(!!selection.length||all)&&<div className="care-selection" role="region" aria-label="Selected entries"><strong>{all?'All matching entries':selection.length+' selected'}{all&&exclusions.length?` except ${exclusions.length}`:''}</strong>{!all&&<button disabled={busy} onClick={()=>void acceptSelected()}>Accept as is</button>}<button disabled={busy} onClick={()=>void previewBulk()}>Look up again</button>{!all&&selection.length>0&&selection.every(item=>combinesEntries(item.module))&&<button disabled={!groupingAllowed(selection,combinesEntries)} aria-describedby={selection.length>maxGroupedAlbums?'group-limit':undefined} onClick={()=>{setGrouping(true);onQuery({item:'',group:selection.map(i=>i.id).join(',')});}}>Group as one album</button>}{!all&&selection.length>maxGroupedAlbums&&selection.every(item=>combinesEntries(item.module))&&<span id="group-limit">Group up to {maxGroupedAlbums} albums at a time.</span>}<button onClick={()=>{setSelection([]);setAll(undefined);setExclusions([]);setGrouping(false);}}>Clear selection</button></div>}
   {entries.items.length>0&&!all&&<button className="review-select-all" onClick={()=>{setAll({collection_id:collection||null,search,reason:(reasonFilter.code||null) as S['MetadataCareQuery']['reason'],module:reasonFilter.module||null,level:null,needs_attention:true,setup_system:system||null,intake_id:intake||null,include_polish:polish,cursor:null,limit:null});setExclusions([]);setSelection([]);}}>Select all matching entries</button>}
   {/* One list: an import that never became an entry is its own row, first;
       every other import's trouble is a reason on its entry's row. */}
   <div className="care-rows" aria-busy={entries.loading||problems.loading}>{problems.items.map(summary=><IngestRow key={summary.import_id} summary={summary} selected={ingestId===summary.import_id} onOpen={()=>leave(()=>onQuery({ingest:summary.import_id,item:''}))} action={rowFixes(summary.reasons??[],'',summary.collection_id)}/>)}{!problems.more&&entries.items.map((row,index)=>{const nice=polish&&niceToHaveOnly(row.reasons);return <React.Fragment key={row.id}>{nice&&(index===0||!niceToHaveOnly(entries.items[index-1].reasons))&&<h3 className="review-divider">Nice-to-haves</h3>}<div className={`review-row ${itemId===row.id?'selected':''} ${nice?'nice-to-have':''}`}><label className="review-select"><input type="checkbox" aria-label={`Select ${row.title}`} checked={all?!exclusions.includes(row.id):selection.some(value=>value.id===row.id)} onChange={event=>{if(all)setExclusions(current=>event.target.checked?current.filter(id=>id!==row.id):[...current,row.id]);else setSelection(current=>event.target.checked?[...current,row]:current.filter(value=>value.id!==row.id));}}/></label><button className="review-row-main care-row" data-item-id={row.id} onClick={()=>openEntry(row)}><Cover item={row}/><span className="row-text"><strong>{row.title}</strong><small>{row.subtitle||(row.module==='org.junk.games'?'No system or edition details':'No artist or edition details')}</small>{settling(row)?<small>{!identifying(row)?'Updating':row.matching!.phase==='queued'?'Queued':'Identifying'}</small>:<ReasonChips reasons={row.reasons}/>}</span></button>{!settling(row)&&rowFixes(row.reasons,row.module,row.collection_id,row)}</div></React.Fragment>;})}</div>
   {!entries.items.length&&!problems.items.length&&!entries.loading&&!problems.loading&&<p className="review-empty">{filtersOn?'Nothing here matches these filters.':polish?'Nothing needs you, and nothing could be better.':'Nothing needs you right now.'}</p>}
   {problems.more?<AutoMore more loading={problems.loading} onMore={problems.loadMore} shown={problems.items.length} label="rows"/>:<AutoMore more={entries.more} loading={entries.loading} onMore={entries.loadMore} shown={entries.items.length+problems.items.length} label="rows"/>}
  </section>}
  {tab==='progress'&&<section className="review-group" aria-label="Working">{running.items.map(summary=><IngestRow key={summary.import_id} summary={summary} selected={ingestId===summary.import_id} onOpen={()=>leave(()=>onQuery({ingest:summary.import_id,item:''}))}/>)}{!running.items.length&&!running.loading&&<p className="review-empty">Nothing is importing right now.</p>}<AutoMore more={running.more} loading={running.loading} onMore={running.loadMore} shown={running.items.length} label="imports"/></section>}
  {tab==='added'&&<section className="review-group" aria-label="Done recently">{added.items.map(entry=><div key={entry.id} className="review-row"><button className="review-row-main" onClick={()=>onOpenEntry(entry.id,entry.collection_id)}>{entry.artwork?<img alt="" src={`/api/v1/collections/${entry.collection_id}/assets/${entry.artwork.id}/thumbnail`}/>:<span className="care-cover-empty" aria-hidden="true">♪</span>}<span className="row-text"><strong>{entry.title}</strong><small>{[entry.subtitle,`${entry.imports} ${entry.imports===1?'import':'imports'}`,new Date(entry.finished_at).toLocaleString()].filter(Boolean).join(' · ')}</small></span></button><button className="review-action" onClick={()=>onOpenEntry(entry.id,entry.collection_id)}>Open</button></div>)}{!added.items.length&&!added.loading&&<p className="review-empty">Nothing has been added yet.</p>}<AutoMore more={added.more} loading={added.loading} onMore={added.loadMore} shown={added.items.length} label="entries"/></section>}
 </div>
 {batchId&&<div><button className="care-return" onClick={()=>onBatch('')}>Back to the list</button><BulkReview key={batchId} id={batchId} onOpen={(item)=>{onBatch('');onQuery({item});}} onSessionExpired={onSessionExpired}/></div>}
 {!batchId&&grouping&&!!groupItems.length&&<AlbumGrouping key={groupIds} userId={userId} items={groupItems} onCancel={()=>{setGrouping(false);onQuery({group:''});}} onCompleted={destination=>{setGrouping(false);setSelection([]);setRevision(value=>value+1);onQuery({item:destination,group:''});}}/>}
 {ingestId&&!itemId&&!grouping&&!batchId&&<section className="care-review" aria-label="Selected import" tabIndex={-1}><button className="care-return" onClick={()=>leave(()=>onQuery({ingest:''}))}>Back to the list</button><GuidedIngest key={ingestId} initialImportId={ingestId} collectionId={collection} busy={busy} setBusy={setBusy} onPublished={item=>{onChanged(item);setRevision(v=>v+1);}} onError={fail}/></section>}
 {itemId&&!grouping&&!batchId&&<section className="care-review" aria-label="Review selected entry" tabIndex={-1}><div className="review-panel-nav"><button className="care-return" onClick={()=>leave(()=>{const open=itemId;onQuery({item:''});focusRow(open);})}>Back to the list</button>{next&&<button className="primary" onClick={()=>openEntry(next)}>Next entry ›</button>}</div>{detailError&&<p role="alert" className="notice error">{detailError}</p>}{selected?<><header><Cover item={selected}/><div><h2>{selected.title}</h2><p>{selected.subtitle}</p><p className="muted">{selected.captures.length?'Original files saved ✓':'No original files attached'}</p><div className="button-row"><button onClick={()=>onLibrary(selected)}>Open in Library</button>{selected.content_permissions.can_edit&&<button onClick={()=>setRemoval(selected)}>Remove or delete…</button>}</div></div></header>{selected.merge_group&&<GroupUndo item={selected} groupId={selected.merge_group} onChanged={()=>{setRevision(value=>value+1);onQuery({item:''});}}/>}{selected.domain.module==='org.junk.music'&&<RelatedAlbums key={`groups:${selected.id}`} proposed={proposesGrouping(reviewReasons?.id===selected.id?reviewReasons.reasons:undefined,entries.items.find(row=>row.id===selected.id)?.reasons)} onOpen={item=>openEntry(toRow(item))} item={selected} onReview={items=>{setSelection(items.map(toRow));setGroupItems(items);setGrouping(true);onQuery({item:'',group:items.map(i=>i.id).join(',')});}} onSeparated={()=>setRevision(value=>value+1)} onSessionExpired={onSessionExpired}/>}<MetadataReview key={`care:${selected.id}:${selected.merge_group||'ungrouped'}`} userId={userId} item={selected} onChanged={item=>{setSelected(item);onChanged(item);entries.reload();}} onReviewReasons={reasons=>setReviewReasons({id:selected.id,reasons})} onSessionExpired={onSessionExpired}/>{selected.domain.module==='org.junk.music'&&<section id="fix-formats" className="review-formats" aria-label="Extra formats"><h4>Extra formats</h4><p className="muted">The originals always play. Extra FLAC or Opus copies, and any that were only partly made, are managed with the album’s extra formats.</p><button onClick={()=>onOpenFormats(selected.id,selected.collection_id)}>Open extra formats</button></section>}<ImportDetails item={selected} collection={selected.collection_id} onChanged={onChanged} onSessionExpired={onSessionExpired}/>{next&&<div className="review-panel-nav"><button className="primary" onClick={()=>openEntry(next)}>Next entry ›</button></div>}</>:!detailError&&<p role="status">Loading…</p>}</section>}{removalNotice&&<div role="status" className="notice">{removalNotice.text}{removalNotice.removed&&<button onClick={()=>onLibrary(removalNotice.removed!)}>Open in Library</button>}<button onClick={()=>setRemovalNotice(undefined)} aria-label="Dismiss notice">×</button></div>}{removal&&<RemoveEntryDialog key={removal.id} item={removal} onClose={()=>setRemoval(undefined)} onSessionExpired={onSessionExpired} onDone={({removed,kept,freed})=>{const entry=removal;setRemoval(undefined);setRemovalNotice(kept?{text:`Deleted the files of “${entry.title}” and freed ${bytes(freed??0)}. The entry stays.`}:freed!==undefined?{text:`Deleted “${entry.title}” permanently and freed ${bytes(freed)}.`}:removed?{text:`Removed “${entry.title}”. It’s listed under Removed entries in the Library, where you can restore it or delete it permanently.`,removed}:undefined);if(!kept)onQuery({item:''});else setRevision(value=>value+1);entries.reload();}}/>}
 </section>;
}

function GroupingSuggestions({item,onReview,onOpen,onSeparated,onSessionExpired}:{item:Item;onReview:(items:Item[])=>void;onOpen:(item:Item)=>void;onSeparated:()=>void;onSessionExpired:()=>void}){const [items,setItems]=useState<Item[]>([]),[selected,setSelected]=useState<string[]>([]),[cursor,setCursor]=useState<string|null>(null),[error,setError]=useState(''),[busy,setBusy]=useState(false),[reads,setReads]=useState(0);useEffect(()=>{const controller=new AbortController();api<{items:Item[];next_cursor:string|null}>(`/items/${item.id}/album-group-proposals?limit=25`,{signal:controller.signal}).then(p=>{setItems(p.items);setCursor(p.next_cursor);setSelected(v=>v.filter(id=>p.items.some(i=>i.id===id)));}).catch(e=>{if(controller.signal.aborted)return;if(isApiRequestError(e)&&e.code==='unauthenticated')onSessionExpired();else setError(requestErrorMessage(e));});return()=>controller.abort();},[item.id,item.revision,reads]);
 // "These are separate": the ticked entries, or with none ticked every one
 // listed, are recorded as different albums, so Review stops suggesting
 // them. Asked first; they can still be grouped by hand later.
 async function keepSeparate(){const ids=selected.length?selected:items.map(i=>i.id);if(!ids.length||!window.confirm(`Keep “${item.title}” separate from ${ids.length===1?'this entry':`these ${ids.length} entries`}? Review stops suggesting they’re one album. You can still group them by hand later.`))return;setBusy(true);setError('');try{const review=await api<S['MetadataReviewView']>(`/items/${item.id}/metadata`);await api(`/items/${item.id}/metadata`,{method:'PUT',body:JSON.stringify({expected_revision:review.revision,change:{change:'keep_separate',item_ids:ids}})});setSelected([]);setReads(v=>v+1);onSeparated();}catch(e){if(isApiRequestError(e)&&e.code==='unauthenticated')onSessionExpired();else setError(requestErrorMessage(e));}finally{setBusy(false);}}
 return <>{error&&<p role="alert" className="notice error">{error}</p>}{items.length?<section aria-label="Album grouping proposals"><p className="muted">These entries matched the same album. Tick the ones that belong with this entry and choose Check the grouping to combine them into one album that keeps every copy. If they are different albums, choose These are separate. If one is the same disc imported twice, open it and choose Remove or delete.</p>{items.map(i=><div className="grouping-proposal" key={i.id}><label className="care-row"><input type="checkbox" checked={selected.includes(i.id)} onChange={e=>setSelected(v=>e.target.checked?[...v,i.id]:v.filter(id=>id!==i.id))}/><Cover item={i}/><strong>{i.title}</strong>{i.subtitle&&<small>{i.subtitle}</small>}</label><button type="button" onClick={()=>onOpen(i)}>Open</button></div>)}{cursor&&<button onClick={async()=>{try{const p=await api<{items:Item[];next_cursor:string|null}>(`/items/${item.id}/album-group-proposals?limit=25&cursor=${cursor}`);setItems(v=>[...v,...p.items]);setCursor(p.next_cursor);}catch(e){setError(requestErrorMessage(e));}}}>More proposals</button>}<div className="button-row"><button disabled={busy||!selected.length||selected.length>31} onClick={()=>onReview([item,...items.filter(i=>selected.includes(i.id))])}>Check the grouping</button><button disabled={busy||selected.length>64||(!selected.length&&items.length>64)} onClick={()=>void keepSeparate()}>{selected.length?'These are separate':items.length===1?'These are separate':'All of these are separate'}</button></div></section>:null}</>;}

// Open from the start when the entry is waiting on this decision.
function RelatedAlbums({proposed,...props}:React.ComponentProps<typeof GroupingSuggestions>&{proposed:boolean}){const [open,setOpen]=useState(proposed);useEffect(()=>{if(proposed)setOpen(true);},[proposed]);return <details id="fix-group" open={open} onToggle={event=>setOpen(event.currentTarget.open)}><summary>{proposed?'Possibly the same album':'Related albums'}</summary>{open&&<GroupingSuggestions {...props}/>}</details>;}
