import React,{useEffect,useRef,useState,api,isApiRequestError,requestErrorMessage,collectionType,type EntryPartProps} from './runtime';
import type {components} from './generated/api';
import ActionMenu from './action-menu';
import LazyManagement from './lazy-management';
import {problemFix,type ProblemFix,type FixContext} from './entry-problems';
import {requestTrackEditing} from './music-tracks';
import {Artwork,entryMenuItems,type EntryMenuHandlers} from './entry-parts';
import type {EntryTab,EntryTabProps} from './entry-tab';
import EntryOverview from './entry-overview';
import EntryIdentity from './entry-identity';
import EntryCopies from './entry-copies';
import EntryFiles from './entry-files';
import EntryAttachments from './entry-attachments';
import ReviewQueueBar from './review-queue-bar';

// One full-width page per entry, five tabs. It replaces the Library side
// pane, the Edit entry dialog and the Review fix panel. Curator parts load
// from curation.js (served only where curation is allowed), so viewers never
// download them. The entry page owner is expected to rework each tab.

type Item=components['schemas']['PresentedItem'];
type CollectionType=components['schemas']['ModuleDescriptor'];
type Review=components['schemas']['MetadataReviewView'];
type Ingest=components['schemas']['IngestDetail'];
type Job=components['schemas']['JobView'];
const finished=new Set<Job['state']>(['completed','failed','cancelled']);
export type {EntryTab} from './entry-tab';
export const entryTabs:EntryTab[]=['overview','identity','copies','files','attachments'];
const tabLabels:Record<EntryTab,string>={overview:'Overview',identity:'Identity',copies:'Copies',files:'Files',attachments:'Attachments'};

export type Props=EntryMenuHandlers&{
 itemId:string;tab:string;from:string;userId:string;curation:boolean;refresh:number;collectionTypes:CollectionType[];
 // `replace` corrects the address without adding a history entry.
 onTab:(tab:EntryTab,replace?:boolean)=>void;onBack:()=>void;
 // The entry belongs to this collection; the shell selects it.
 onCollection:(collection:string)=>void;
 onLoaded:(item:Item)=>void;onChanged:()=>void;onSessionExpired:()=>void;
 onAddPartToList:(item:Item,source?:string,track?:number)=>void;
 // Opens another entry inside the Review queue, keeping `from=review`.
 onOpenReviewEntry:(item:string)=>void;
 // For the problem strip: a Settings section of a collection, and one
 // import's page in Activity (`work` is its work link, such as import:<id>).
 canAdminister:boolean;
 onOpenSettings:(section:string,collection:string)=>void;
 onOpenWork:(work:string)=>void;
};

function loadError(error:unknown){
 if(isApiRequestError(error)&&error.status===400)return 'This address does not point to an entry.';
 if(isApiRequestError(error)&&[403,404].includes(error.status))return 'This entry is unavailable or you no longer have access.';
 return requestErrorMessage(error);
}

export default function EntryPage(props:Props){
 const {itemId,tab,from,userId,curation,refresh,collectionTypes,onTab,onBack,onCollection,onLoaded,onChanged,onSessionExpired,onAddPartToList}=props;
 const [item,setItem]=useState<Item>();const [error,setError]=useState('');const [retry,setRetry]=useState(0);const [retryable,setRetryable]=useState(true);
 // A failed reload keeps showing the loaded entry (and any half-typed form)
 // with a notice; only a first load that fails shows the error alone.
 useEffect(()=>{const controller=new AbortController();setError('');api<Item>(`/items/${encodeURIComponent(itemId)}`,{signal:controller.signal}).then(value=>{if(!controller.signal.aborted){setItem(value);onLoaded(value);}}).catch(e=>{if(controller.signal.aborted)return;if(isApiRequestError(e)&&e.code==='unauthenticated')onSessionExpired();else{setError(loadError(e));setRetryable(!(isApiRequestError(e)&&e.status===400));}});return()=>controller.abort();},[itemId,refresh,retry]);
 const heading=useRef<HTMLHeadingElement>(null);const loaded=item?.id===itemId;const tabBar=useRef<HTMLElement>(null);
 // On a narrow screen the tabs scroll sideways; the bar marks which edges
 // hide more tabs so CSS can fade them as a cue.
 useEffect(()=>{const bar=tabBar.current;if(!bar)return;const mark=()=>{bar.dataset.moreBefore=String(bar.scrollLeft>1);bar.dataset.moreAfter=String(bar.scrollLeft+bar.clientWidth<bar.scrollWidth-1);};const chosen=bar.querySelector<HTMLElement>('[aria-current="page"]');if(chosen&&(chosen.offsetLeft<bar.scrollLeft||chosen.offsetLeft+chosen.offsetWidth>bar.scrollLeft+bar.clientWidth))bar.scrollLeft=chosen.offsetLeft-16;mark();bar.addEventListener('scroll',mark,{passive:true});window.addEventListener('resize',mark);return()=>{bar.removeEventListener('scroll',mark);window.removeEventListener("resize",mark);};},[loaded,tab]);
 useEffect(()=>{if(loaded)heading.current?.focus({preventScroll:true});},[loaded]);
 useEffect(()=>{if(loaded&&item)onCollection(item.collection_id);},[loaded,item?.collection_id]);
 useEffect(()=>{document.title=loaded&&item?`${item.title} · Junk Collector`:'Junk Collector';},[loaded,item?.title]);
 const type=collectionType(loaded?item!.domain.module:undefined);
 const canEdit=!!item&&curation&&item.content_permissions.can_edit&&!item.deleted;
 // Viewers see Overview and Attachments only.
 const tabs:EntryTab[]=canEdit?entryTabs:['overview','attachments'];
 const current:EntryTab=tabs.includes(tab as EntryTab)?tab as EntryTab:'overview';
 useEffect(()=>{if(loaded&&tab&&tab!==current)onTab(current,true);},[loaded,tab,current]);
 // A problem strip button that leads to another tab: once that tab shows,
 // look for the place each frame (its parts load lazily) and stop when it is
 // reached or after a few seconds.
 const [pending,setPending]=useState<{tab:EntryTab;reach:()=>boolean;until:number}>();
 // A fix the strip made changes what the shown tab read (Identity lists the
 // same reasons); the tab reads again, unless it holds unsaved changes.
 const [tabReads,setTabReads]=useState(0);
 useEffect(()=>{if(!pending||current!==pending.tab)return;let frame=0;const {until}=pending;
  const step=()=>{if(pending.reach()||Date.now()>until){setPending(undefined);return;}frame=requestAnimationFrame(step);};
  step();return()=>cancelAnimationFrame(frame);},[pending,current]);
 const back=<nav className="entry-return" aria-label="Entry navigation"><button type="button" onClick={onBack}>‹ {from==='review'?'Review':'Library'}</button>{from==='review'&&<ReviewQueueBar itemId={itemId} collection={loaded?item!.collection_id:''} onOpenEntry={props.onOpenReviewEntry} onSessionExpired={onSessionExpired}/>}</nav>;
 // An address that names no entry cannot succeed on retry.
 const notice=error&&<div role="alert" className="notice error">{error}{retryable&&<> <button type="button" onClick={()=>setRetry(v=>v+1)}>Retry</button></>}</div>;
 if(!loaded)return <>{back}{notice||<p role="status">Loading entry…</p>}</>;
 const entry=item!;
 const listEditing=curation&&entry.effective_permissions.can_curate&&!entry.deleted;
 const changed=(next:Item)=>{setItem(next);onChanged();};
 const fixed=(next:Item)=>{changed(next);if(!document.querySelector('.entry-tab [data-unsaved="true"]'))setTabReads(v=>v+1);};
 const editor=(section:string)=><LazyManagement key={`${entry.id}/${section}`} name="curation" props={{section,item:entry,collectionTypes,onSaved:(saved:Item)=>{if(saved.id===entry.id)changed(saved);else props.onOpenEntry(saved.id);},onSessionExpired}}/>;
 const partProps:EntryPartProps={item:entry,canEdit,onAddToList:listEditing?(source,track)=>onAddPartToList(entry,source,track):undefined,onOpenFiles:()=>onTab('files'),onOpenActivity:props.onActivity,onChanged:changed,onSessionExpired,editor};
 const facts=type.components.facts?.(entry)??[entry.subtitle].filter(Boolean);
 // Extra formats are on the Files tab, the same place the strip leads to.
 const menu=entryMenuItems(entry,curation,{...props,onExtraFormats:()=>go({kind:'place',tab:'files',section:'entry-extra-formats'})});
 const {HeaderActions,Problems}=type.components;
 const fixContext:FixContext={tracks:entry.supports_listening&&!entry.deleted,settings:(type.components.settings||[]).map(value=>({section:`${type.key}/${value.id}`,fixes:value.fixes||[],allowed:value.requires==='administer'?props.canAdminister:value.requires==='manage'?entry.effective_permissions.can_manage_access:entry.effective_permissions.can_curate}))};
 function go(fix:ProblemFix){
  if(fix.kind==='remove')props.onRemove();
  else if(fix.kind==='review')props.onReview();
  else if(fix.kind==='work')props.onOpenWork(fix.work);
  else if(fix.kind==='settings')props.onOpenSettings(fix.section,entry.collection_id);
  else if(fix.kind==='tracks'){setPending({tab:'overview',reach:()=>requestTrackEditing(entry.id),until:Date.now()+8000});if(current!=='overview')onTab('overview');}
  else if(fix.kind==='place'){setPending({tab:fix.tab,reach:()=>reachSection(fix.section,fix.fallback),until:Date.now()+8000});if(current!==fix.tab)onTab(fix.tab);}
 }
 const tabProps:EntryTabProps={entry,type,partProps,userId,canEdit,refresh,editor,onTab:value=>onTab(value),onChanged:changed,onSessionExpired};
 return <article className="entry-page" aria-labelledby="entry-title">
  {back}{notice}
  <header className="entry-header">
   <Artwork item={entry} retryable/>
   <div className="entry-heading"><h1 id="entry-title" ref={heading} tabIndex={-1}>{entry.title}</h1>{facts.length>0&&<p className="entry-facts">{facts.join(' · ')}</p>}</div>
   <div className="entry-actions">{HeaderActions&&<HeaderActions {...partProps}/>}{menu.length>0&&<ActionMenu label={`${entry.title} actions`}>{menu}</ActionMenu>}</div>
  </header>
  <EntryProblems item={entry} curation={canEdit} Problems={Problems} context={fixContext} onGo={go} onChanged={fixed} onSessionExpired={onSessionExpired}/>
  {/* Tab and section changes replace the history entry, so Back leaves the page instead of stepping through tabs. */}
  <nav ref={tabBar} className="entry-tabs" aria-label={`${entry.title} sections`}>{tabs.map(value=><button key={value} type="button" aria-current={value===current?'page':undefined} onClick={()=>{setPending(undefined);onTab(value);}}>{tabLabels[value]}</button>)}</nav>
  <section key={tabReads} className="entry-tab" aria-label={tabLabels[current]}>
   {current==='overview'&&<EntryOverview {...tabProps}/>}
   {current==='identity'&&<EntryIdentity {...tabProps}/>}
   {current==='copies'&&<EntryCopies {...tabProps}/>}
   {current==='files'&&<EntryFiles {...tabProps}/>}
   {current==='attachments'&&<EntryAttachments {...tabProps}/>}
  </section>
 </article>;
}

// A request stopped because the strip stopped following it.
const signalled=(e:unknown)=>e instanceof DOMException&&e.name==='AbortError';

// Scrolls to a section of the shown tab and moves focus there. False while
// the section is not on the page yet.
function reachSection(id:string,fallback?:string){
 const target=document.getElementById(id)||(fallback?document.getElementById(fallback):null);
 if(!target)return false;
 target.scrollIntoView({block:'start'});
 const heading=target.matches('h1,h2,h3,h4,h5,h6')?target:target.querySelector<HTMLElement>('h1,h2,h3,h4,h5,h6')||target;
 if(!heading.hasAttribute('tabindex'))heading.setAttribute('tabindex','-1');
 heading.focus({preventScroll:true});
 return true;
}

// Problem strip: what this entry still needs from a person: the same reasons
// Review lists for it, each with the server's ways out, plus notices the
// type supplies. A way out is a button only when it works from here (see
// entry-problems.ts): the strip accepts, retries or discards itself, and
// opens the place for the rest. With nothing to say it is empty, and CSS
// hides it.
function EntryProblems({item,curation,Problems,context,onGo,onChanged,onSessionExpired}:{item:Item;curation:boolean;Problems?:React.ComponentType<{item:Item}>;context:FixContext;onGo:(fix:ProblemFix)=>void;onChanged:(item:Item)=>void;onSessionExpired:()=>void}){
 const [review,setReview]=useState<Review>();const [failed,setFailed]=useState(false);const [retry,setRetry]=useState(0);
 const [busy,setBusy]=useState(false);const [error,setError]=useState('');
 // A failed read says so, with Retry, rather than look like nothing is wrong.
 useEffect(()=>{if(!curation){setReview(undefined);setFailed(false);return;}const controller=new AbortController();setFailed(false);api<Review>(`/items/${item.id}/metadata`,{signal:controller.signal}).then(value=>{if(!controller.signal.aborted)setReview(value);}).catch(e=>{if(controller.signal.aborted)return;if(isApiRequestError(e)&&e.code==='unauthenticated')onSessionExpired();else setFailed(true);});return()=>controller.abort();},[item.id,item.revision,curation,retry]);
 // A check the strip started runs in the background; the strip follows it
 // until it ends, and stops following when the entry changes or the page
 // closes.
 const [checking,setChecking]=useState(false);const follow=useRef<AbortController|null>(null);
 useEffect(()=>{setError('');return()=>{follow.current?.abort();follow.current=null;setChecking(false);};},[item.id]);
 async function followJob(id:string){
  follow.current?.abort();const controller=new AbortController();follow.current=controller;const signal=controller.signal;
  window.dispatchEvent(new Event('collector-jobs-updated'));
  for(;;){const job=await api<Job>(`/jobs/${id}`,{signal});if(finished.has(job.state)){window.dispatchEvent(new Event('collector-jobs-updated'));return job;}await new Promise(resolve=>setTimeout(resolve,1500));signal.throwIfAborted();}
 }
 const reasons=curation?review?.review_reasons??[]:[];
 // Fixes done here change the entry on the server; the strip then reads
 // the entry and its reasons again.
 async function perform(reason:Review['review_reasons'][number],fix:ProblemFix){
  if(!review)return;
  if(fix.kind==='discard'&&!window.confirm('Discard this import? Its imported files are deleted. The rest of the entry stays.'))return;
  setBusy(true);setError('');
  try{
   if(fix.kind==='accept')setReview(await api<Review>(`/items/${item.id}/metadata`,{method:'PUT',body:JSON.stringify({expected_revision:review.revision,change:{change:'accept_review',reason:reason.code,state:review.review_state}})}));
   else if(fix.kind==='retry'&&fix.import)await api(`/ingests/${fix.import}/retry`,{method:'POST',body:JSON.stringify({job_id:fix.job??null})});
   else if(fix.kind==='retry')await api(`/jobs/${fix.job}/retry`,{method:'POST'});
   else if(fix.kind==='verify'){
    const {job_id}=await api<{job_id:string}>(`/items/${item.id}/verify`,{method:'POST'});
    setChecking(true);
    let job:Job;try{job=await followJob(job_id);}finally{setChecking(false);}
    const [next,fresh]=await Promise.all([api<Item>(`/items/${item.id}`),api<Review>(`/items/${item.id}/metadata`)]);
    onChanged(next);setReview(fresh);
    if(job.state!=='completed')setError(job.state==='cancelled'?'The check of the files was cancelled.':`The check of the files failed: ${job.error||job.limitation||'no reason given'}.`);
    else if(fresh.review_reasons.some(value=>value.code===reason.code))setError('Checked again: a saved file still doesn’t match what was imported.');
    return;
   }
   else if(fix.kind==='discard'){const detail=await api<Ingest>(`/ingests/${fix.import}`);await api(`/ingests/${fix.import}/discard`,{method:'POST',body:JSON.stringify({expected_revision:detail.import.revision})});}
   onChanged(await api<Item>(`/items/${item.id}`));setRetry(v=>v+1);
  }catch(e){if(signalled(e))return;if(isApiRequestError(e)&&e.code==='unauthenticated')onSessionExpired();else{setError(requestErrorMessage(e));setRetry(v=>v+1);}}
  finally{setBusy(false);}
 }
 const notice=item.content_permissions.message;
 return <section className="entry-problems" aria-label="Needs you" aria-busy={busy}>
  {notice&&<p className="notice" role="note">{notice}</p>}
  {item.deleted&&!item.merged_into&&<p className="notice">This entry is removed. Restore it to download or play its files.</p>}
  {Problems&&<Problems item={item}/>}
  {failed&&<p role="alert" className="notice error">What this entry still needs could not be loaded. <button type="button" onClick={()=>setRetry(v=>v+1)}>Retry</button></p>}
  {reasons.length>0&&<><p><strong>{reasons.length===1?'1 thing needs you':`${reasons.length} things need you`}</strong></p>
   <ul className="entry-problem-list">{reasons.map(reason=><li key={reason.code}><span>{reason.sentence}</span>{reason.ways_out.map(way=>{const fix=problemFix(reason,way.action,context);if(!fix)return null;const here=fix.kind==='accept'||fix.kind==='retry'||fix.kind==='verify'||fix.kind==='discard';
    return <button key={way.action} type="button" disabled={busy} onClick={()=>here?void perform(reason,fix):onGo(fix)}>{way.label}</button>;})}</li>)}</ul></>}
  {checking&&<p role="status">Checking the files…</p>}
  {error&&<p role="alert" className="notice error">{error}</p>}
 </section>;
}
