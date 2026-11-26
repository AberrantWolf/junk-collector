import React,{useEffect,useRef,useState,api,isApiRequestError,requestErrorMessage,collectionType,type EntryPartProps} from './runtime';
import type {components} from './generated/api';
import ActionMenu from './action-menu';
import LazyManagement from './lazy-management';
import type {ReviewAction} from './review-reasons';
import {Artwork,entryMenuItems,type EntryMenuHandlers} from './entry-parts';
import type {EntryTab,EntryTabProps,AnalysisTarget} from './entry-tab';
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
};

function loadError(error:unknown){
 if(isApiRequestError(error)&&error.status===400)return 'This address does not point to an entry.';
 if(isApiRequestError(error)&&[403,404].includes(error.status))return 'This entry is unavailable or you no longer have access.';
 return requestErrorMessage(error);
}

export default function EntryPage(props:Props){
 const {itemId,tab,from,userId,curation,refresh,collectionTypes,onTab,onBack,onCollection,onLoaded,onChanged,onSessionExpired,onAddPartToList}=props;
 const [item,setItem]=useState<Item>();const [error,setError]=useState('');const [retry,setRetry]=useState(0);const [retryable,setRetryable]=useState(true);const [analysis,setAnalysis]=useState<AnalysisTarget>();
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
 const back=<nav className="entry-return" aria-label="Entry navigation"><button type="button" onClick={onBack}>‹ {from==='review'?'Review':'Library'}</button>{from==='review'&&<ReviewQueueBar itemId={itemId} collection={loaded?item!.collection_id:''} onOpenEntry={props.onOpenReviewEntry} onSessionExpired={onSessionExpired}/>}</nav>;
 // An address that names no entry cannot succeed on retry.
 const notice=error&&<div role="alert" className="notice error">{error}{retryable&&<> <button type="button" onClick={()=>setRetry(v=>v+1)}>Retry</button></>}</div>;
 if(!loaded)return <>{back}{notice||<p role="status">Loading entry…</p>}</>;
 const entry=item!;
 const listEditing=curation&&entry.effective_permissions.can_curate&&!entry.deleted;
 const changed=(next:Item)=>{setItem(next);onChanged();};
 const editor=(section:string)=><LazyManagement key={`${entry.id}/${section}`} name="curation" props={{section,item:entry,collectionTypes,analysis,onAnalysis:(target:AnalysisTarget)=>{setAnalysis(target);onTab('files');},onSaved:(saved:Item)=>{if(saved.id===entry.id)changed(saved);else props.onOpenEntry(saved.id);},onSessionExpired}}/>;
 const partProps:EntryPartProps={item:entry,canEdit,onAddToList:listEditing?(source,track)=>onAddPartToList(entry,source,track):undefined,onOpenFiles:()=>onTab('files'),onOpenActivity:props.onActivity,onChanged:changed,onSessionExpired,editor};
 const facts=type.components.facts?.(entry)??[entry.subtitle].filter(Boolean);
 const menu=entryMenuItems(entry,curation,props);
 const {HeaderActions,Problems}=type.components;
 const tabProps:EntryTabProps={entry,type,partProps,userId,canEdit,refresh,analysis,editor,onTab:value=>onTab(value),onChanged:changed,onSessionExpired};
 return <article className="entry-page" aria-labelledby="entry-title">
  {back}{notice}
  <header className="entry-header">
   <Artwork item={entry} retryable/>
   <div className="entry-heading"><h1 id="entry-title" ref={heading} tabIndex={-1}>{entry.title}</h1>{facts.length>0&&<p className="entry-facts">{facts.join(' · ')}</p>}</div>
   <div className="entry-actions">{HeaderActions&&<HeaderActions {...partProps}/>}{menu.length>0&&<ActionMenu label={`${entry.title} actions`}>{menu}</ActionMenu>}</div>
  </header>
  <EntryProblems item={entry} curation={canEdit} Problems={Problems} onIdentity={current==='identity'?undefined:()=>onTab('identity')} onSessionExpired={onSessionExpired}/>
  {/* Tab and section changes replace the history entry, so Back leaves the page instead of stepping through tabs. */}
  <nav ref={tabBar} className="entry-tabs" aria-label={`${entry.title} sections`}>{tabs.map(value=><button key={value} type="button" aria-current={value===current?'page':undefined} onClick={()=>onTab(value)}>{tabLabels[value]}</button>)}</nav>
  <section className="entry-tab" aria-label={tabLabels[current]}>
   {current==='overview'&&<EntryOverview {...tabProps}/>}
   {current==='identity'&&<EntryIdentity {...tabProps}/>}
   {current==='copies'&&<EntryCopies {...tabProps}/>}
   {current==='files'&&<EntryFiles {...tabProps}/>}
   {current==='attachments'&&<EntryAttachments {...tabProps}/>}
  </section>
 </article>;
}

// Problem strip: what this entry still needs from a person: the same reasons
// Review lists for it, plus notices the type supplies. The Review owner is
// expected to give each reason the same one-click fixes Review offers. With
// nothing to say it is empty, and CSS hides it.
// Ways out the Identity tab itself offers: name, match and cover. "Open
// Identity" is offered only when some reason has one of them. Retry is not
// one: it reruns failed work or an import, which Identity cannot do.
const identityActions=new Set<ReviewAction>(['choose_match','search','name_it','use_match_name','add_cover']);
function EntryProblems({item,curation,Problems,onIdentity,onSessionExpired}:{item:Item;curation:boolean;Problems?:React.ComponentType<{item:Item}>;onIdentity?:()=>void;onSessionExpired:()=>void}){
 const [reasons,setReasons]=useState<Review['review_reasons']>([]);const [failed,setFailed]=useState(false);const [retry,setRetry]=useState(0);
 // A failed read says so, with Retry, rather than look like nothing is wrong.
 useEffect(()=>{if(!curation){setReasons([]);setFailed(false);return;}const controller=new AbortController();setFailed(false);api<Review>(`/items/${item.id}/metadata`,{signal:controller.signal}).then(value=>{if(!controller.signal.aborted)setReasons(value.review_reasons);}).catch(e=>{if(controller.signal.aborted)return;if(isApiRequestError(e)&&e.code==='unauthenticated')onSessionExpired();else setFailed(true);});return()=>controller.abort();},[item.id,item.revision,curation,retry]);
 const notice=item.content_permissions.message;
 return <section className="entry-problems" aria-label="Needs you">
  {notice&&<p className="notice" role="note">{notice}</p>}
  {item.deleted&&!item.merged_into&&<p className="notice">This entry is removed. Restore it to download or play its files.</p>}
  {Problems&&<Problems item={item}/>}
  {failed&&<p role="alert" className="notice error">What this entry still needs could not be loaded. <button type="button" onClick={()=>setRetry(v=>v+1)}>Retry</button></p>}
  {reasons.length>0&&<p><strong>{reasons.length===1?'1 thing needs you':`${reasons.length} things need you`}:</strong> {reasons.map(reason=>reason.label).join(' · ')}{onIdentity&&reasons.some(reason=>reason.ways_out.some(way=>identityActions.has(way.action)))&&<> <button type="button" onClick={onIdentity}>Open Identity</button></>}</p>}
 </section>;
}
