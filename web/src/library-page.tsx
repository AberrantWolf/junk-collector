import React,{useEffect,useRef,useState,api,isApiRequestError,requestErrorMessage,retainUnchanged,collectionType,collectionTypeOf,knownCollectionTypes,type EntryPartProps} from './runtime';
import type {components} from './generated/api';
import {useBrowseScrollRestore,type ScrollTarget} from './browse-scroll-restore';
import MoreButton from './more-button';
import {entryMenuItems,type EntryMenuHandlers} from './entry-parts';
import {LibraryRowView,Detail} from './library-rows';
import LibraryFilters from './library-filters';
import LibrarySelection from './library-selection';
import type {BrowseLocation} from './browse-navigation';
import type {EntryTab} from './entry-tab';

// The Library page: heading, sort and filter, the list of entries and the
// side pane. Owned by chunk L4; rows and the pane are L1's
// (library-rows.tsx), filters L2's (library-filters.tsx), selection L3's
// (library-selection.tsx). The router (app.tsx) passes the address and what
// each action does.

type Collection=components['schemas']['PresentedCollection'];
type CollectionType=components['schemas']['ModuleDescriptor'];
type Item=components['schemas']['PresentedItem'];
type LibraryRow=components['schemas']['LibraryEntry'];
type Page=components['schemas']['LibraryPage'];

// The pages read so far for the current scope, kept across visits so coming
// back to the Library shows the same rows and scroll position at once.
type PageCache={scope:string;refresh:number;items:LibraryRow[];cursor:string|null;pages:number;summaryState:Page['summary_state'];catalogRevision:string;membershipRevision:string;poll:number};
let pageCache:PageCache|undefined;
// Signing out forgets the cached rows.
export function resetLibraryCache(){pageCache=undefined;}

// Sorts and filters every type has.
const commonSorts=['title','recently_added'];
const commonFilters=['all','wishlist','files_attached','needs_attention','removed'];

export type Props={
 route:BrowseLocation;userId:string;
 pages:number;onPages:(pages:number)=>void;restore:React.MutableRefObject<ScrollTarget|null>;navigationRevision:number;
 curation:boolean;canCurate:boolean;canAdminister:boolean;canAddAnywhere:boolean;
 collectionTypes:CollectionType[];collection?:Collection;noCollections:boolean;refresh:number;
 onNavigate:(change:Partial<BrowseLocation>,replace?:boolean)=>void;onClose:()=>void;
 onOpenEntry:(item:string,tab:EntryTab,collection:string)=>void;
 menuHandlers:(item:Item)=>EntryMenuHandlers;
 onAddPartToList:(item:Item,source?:string,track?:number)=>void;
 onActivity:(item:string)=>void;
 onCreateCollection:()=>void;onAdd:()=>void;onRefresh:()=>void;
 onFailure:(error:unknown)=>void;onSessionExpired:()=>void;
 // The count beside the page heading, which the router draws.
 onCount:(count:string)=>void;
};

export default function LibraryPage(props:Props){
 const {route,userId,pages,curation,canCurate,canAdminister,collectionTypes,collection:selectedCollection,refresh,onNavigate}=props;
 const {collection,search,sort,filter}=route;
 const [items,setItems]=useState<LibraryRow[]>(()=>pageCache?.scope===scopeOf()?pageCache.items:[]);const [cursor,setCursor]=useState<string|null>(()=>pageCache?.scope===scopeOf()?pageCache.cursor:null);
 const [busy,setBusy]=useState(false);const [error,setError]=useState('');const [listFailed,setListFailed]=useState(false);const [localRefresh,setLocalRefresh]=useState(0);
 const [libraryTotal,setLibraryTotal]=useState<number|null>(null);const [libraryLoaded,setLibraryLoaded]=useState(0);
 const [importPoll,setImportPoll]=useState(0);const [summaryState,setSummaryState]=useState<Page['summary_state']>('ready');
 const [selected,setSelected]=useState<Item>();const [detailError,setDetailError]=useState('');const [detailLoading,setDetailLoading]=useState(false);const [detailRetry,setDetailRetry]=useState(0);
 const detailsRef=useRef<HTMLElement>(null);const listScope=useRef(pageCache?.scope===scopeOf()?scopeOf():'');const generation=useRef(0);
 function scopeOf(){return JSON.stringify([userId,route.collection,route.search,route.sort,route.filter]);}
 const libraryType=selectedCollection?collectionTypeOf(selectedCollection):undefined;
 const shownTypes=libraryType?[libraryType]:knownCollectionTypes();
 const uniqueChoices=<T extends {id:string}>(values:T[])=>values.filter((value,index)=>values.findIndex(other=>other.id===value.id)===index);
 const sortChoices=uniqueChoices(shownTypes.flatMap(type=>type.sorts));
 const filterChoices=uniqueChoices(shownTypes.flatMap(type=>type.filters));
 const chosenFilter=filterChoices.find(choice=>choice.id===filter);
 // A sort or filter this collection's type does not offer (from an old link
 // or another collection) is corrected to the default.
 useEffect(()=>{if(!libraryType)return;const change:Partial<BrowseLocation>={};if(!commonSorts.includes(sort)&&!sortChoices.some(choice=>choice.id===sort))change.sort='title';if(!commonFilters.includes(filter)&&!filterChoices.some(choice=>choice.id===filter))change.filter='all';if(change.sort||change.filter)onNavigate(change,true);},[libraryType?.key,sort,filter]);
 useEffect(()=>{if(busy||!(summaryState!=='ready'||items.some(item=>item.import_in_progress)))return;const timer=setTimeout(()=>setImportPoll(value=>value+1),2000);return()=>clearTimeout(timer);},[collection,search,sort,filter,items,summaryState,importPoll,busy]);
 useEffect(()=>{function escape(event:KeyboardEvent){if(event.key!=='Escape'||document.querySelector('[role="dialog"], :popover-open, .collection-scope[open], .sidebar.menu-open'))return;if(route.item)props.onClose();}document.addEventListener('keydown',escape);return()=>document.removeEventListener('keydown',escape);},[route.item]);
 useEffect(()=>{
  const current=++generation.current;
  const controller=new AbortController();
  const scope=scopeOf();
  const sameScope=listScope.current===scope;
  const previous=sameScope&&pageCache?.scope===scope?pageCache:undefined;
  const allRefresh=refresh*1000+localRefresh;
  const append=previous?.refresh===allRefresh&&previous.poll===importPoll&&previous.pages<pages;
  const background=!!(previous&&previous.refresh===allRefresh&&previous.poll!==importPoll&&previous.pages===pages);
  if(!background){setBusy(true);setListFailed(false);}
  if(!sameScope){
   listScope.current=scope;
   setItems([]);setCursor(null);setLibraryTotal(null);setLibraryLoaded(0);setSummaryState('ready');
  }
  const isCurrent=()=>!controller.signal.aborted&&current===generation.current;
  const scopeQuery=new URLSearchParams({sort,filter});
  if(collection)scopeQuery.set('collection_id',collection);
  if(search)scopeQuery.set('search',search);
  const readCount=()=>api<components['schemas']['CatalogSummary']>(`/library/summary?${scopeQuery}`,{signal:controller.signal}).catch(()=>undefined);
  // A sparse filter can return an empty page while later pages still match.
  const sparse=!!chosenFilter?.sparse;

  async function readPages(start?:PageCache){
   let next=start?.cursor??null;
   let found=start?.items??[];
   let pending:Page['summary_state']=start?.summaryState??'ready';
   let catalogRevision=start?.catalogRevision??'';
   let membershipRevision=start?.membershipRevision??'';
   for(let index=start?.pages??0;index<pages;index++){
    let page:Page;
    do {
     const query=new URLSearchParams(scopeQuery);
     query.set('limit','50');
     if(next)query.set('cursor',next);
     page=await api<Page>(`/library?${query}`,{signal:controller.signal});
     controller.signal.throwIfAborted();
     if(page.summary_state==='retrying'||(page.summary_state==='pending'&&pending==='ready'))pending=page.summary_state;
     next=page.next_cursor??null;
    } while(sparse&&!page.items.length&&next);
    catalogRevision=page.catalog_revision;membershipRevision=page.membership_revision;
    found=[...found,...page.items];
    if(isCurrent()&&(!previous||start)){
     setItems(found);setLibraryLoaded(found.length);setCursor(next);setSummaryState(pending);
    }
    if(!next)break;
   }
   return {items:found,cursor:next,summaryState:pending,catalogRevision,membershipRevision};
  }

  async function refreshRows(start:PageCache){
   const pendingRows=start.items.filter(row=>row.summary_state!=='ready'||row.import_in_progress);
   if(!pendingRows.length)return;
   const changed=new Map<string,LibraryRow>();
   let catalogRevision=start.catalogRevision;
   for(let index=0;index<pendingRows.length;index+=20){
    const rows=pendingRows.slice(index,index+20);
    const query=new URLSearchParams(scopeQuery);
    query.set('row_ids',rows.map(row=>row.id).join(','));
    query.set('membership_revision',start.membershipRevision);
    query.set('max_bytes','131072');
    const page=await api<Page>(`/library?${query}`,{signal:controller.signal});
    if(page.next_cursor||page.items.length!==rows.length)return;
    for(const row of page.items)changed.set(row.id,row);
    catalogRevision=page.catalog_revision;
   }
   const updated=start.items.map(row=>changed.get(row.id)??row);
   const state:Page['summary_state']=updated.some(row=>row.summary_state==='retrying')?'retrying':updated.some(row=>row.summary_state==='pending')?'pending':'ready';
   return {...start,items:updated,summaryState:state,catalogRevision};
  }

  const timer=setTimeout(async()=>{
   try{
    if(previous&&background&&!sparse){
     let updated;
     try{updated=await refreshRows(previous);}
     catch(error){if(!isApiRequestError(error)||error.code!=='revision_conflict')throw error;}
     if(!isCurrent())return;
     if(updated){
      pageCache={...updated,poll:importPoll};
      setItems(current=>retainUnchanged(current,updated.items));setSummaryState(updated.summaryState);setListFailed(false);setError('');
      return;
     }
    }
    // Optional counts share the scope, but never gate the page request.
    const count=readCount();
    let result;
    try{result=await readPages(append?previous:undefined);}
    catch(error){
     if(!isCurrent()||!isApiRequestError(error)||error.code!=='revision_conflict')throw error;
     result=await readPages();
    }
    if(!isCurrent())return;
    pageCache={...result,scope,refresh:allRefresh,poll:importPoll,pages};
    setSummaryState(result.summaryState);setItems(current=>retainUnchanged(current,result.items));setCursor(result.cursor);
    setLibraryLoaded(result.items.length);setListFailed(false);
    if(!background||previous.catalogRevision!==result.catalogRevision)setLibraryTotal(null);
    setError('');setBusy(false);
    const summary=await count;
    if(isCurrent()&&summary?.catalog_revision===result.catalogRevision&&summary.total_is_exact)setLibraryTotal(summary.total_items);
   }catch(error){
    if(!isCurrent())return;
    const accessLost=isApiRequestError(error)&&['forbidden','unauthenticated'].includes(error.code);
    if(!background||accessLost){pageCache=undefined;setCursor(null);}
    if(accessLost){setItems([]);setLibraryTotal(null);setLibraryLoaded(0);}
    if(isApiRequestError(error)&&['revision_conflict','catalog_busy'].includes(error.code)){
     setListFailed(error.status===503);setSummaryState('pending');
     setError(error.status===503?'Library is busy; retrying…':'Library is changing; refreshing…');
    }else{setListFailed(true);if(isApiRequestError(error)&&error.code==='unauthenticated')props.onFailure(error);else setError(requestErrorMessage(error));}
   }finally{if(isCurrent())setBusy(false);}
  },180);
  return()=>{clearTimeout(timer);controller.abort();generation.current++;};
 },[userId,collection,search,sort,filter,refresh,localRefresh,importPoll,pages,chosenFilter?.sparse]);

 useEffect(()=>{
  if(!route.item){setSelected(undefined);setDetailLoading(false);setDetailError('');return;}
  const controller=new AbortController();setSelected(current=>current?.id===route.item?current:undefined);setDetailLoading(true);setDetailError('');
  api<Item>(`/items/${encodeURIComponent(route.item)}`,{signal:controller.signal}).then(item=>{
   if(controller.signal.aborted)return;
   if(item.deleted&&filter!=='removed')throw new Error('This entry was removed. Restore it from Removed entries.');
   if(collection&&item.collection_id!==collection)throw new Error('This entry is not in the selected collection.');
   setSelected(item);
  }).catch(e=>{if(controller.signal.aborted)return;setSelected(undefined);if(isApiRequestError(e)&&e.code==='unauthenticated')props.onSessionExpired();else setDetailError(isApiRequestError(e)&&[403,404].includes(e.status)?'This entry is unavailable or you no longer have access.':requestErrorMessage(e));}).finally(()=>{if(!controller.signal.aborted)setDetailLoading(false);});
  return()=>controller.abort();
 },[userId,route.item,collection,filter,refresh,detailRetry]);
 useEffect(()=>{if(route.item)detailsRef.current?.focus({preventScroll:true});},[route.item,detailLoading]);
 useBrowseScrollRestore(props.restore,!busy&&pageCache?.scope===scopeOf(),props.navigationRevision,!route.item);

 const statusHeading=libraryType?libraryType.statusHeading:(()=>{const headings=[...new Set(items.map(item=>collectionType(item.module).statusHeading))];return headings.length===1?headings[0]:'Checks / identity';})();
 const countText=`${items.length}${cursor?'+':''} ${items.length===1&&!cursor?'entry':'entries'}`;
 useEffect(()=>props.onCount(countText),[countText]);
 const canAddHere=props.canAddAnywhere&&(!selectedCollection||selectedCollection.content_permissions.can_edit);
 return <>
  <LibraryFilters sort={sort} filter={filter} search={search} sortChoices={sortChoices} filterChoices={filterChoices} canCurate={canCurate} onNavigate={onNavigate}/>
  {libraryTotal!==null&&<p role="status" className="muted">{libraryLoaded} of {libraryTotal} entries loaded{busy?'…':''}</p>}
  {summaryState!=='ready'&&<p role={summaryState==='retrying'?'alert':'status'} className="muted">{summaryState==='retrying'?'Some summaries could not be updated. Retrying…':'Updating library summaries…'}</p>}
  {chosenFilter?.description&&<p className="muted">{chosenFilter.description}</p>}{filter==='removed'&&<p className="muted">Removed entries keep their files and history. Open one to restore it or delete it permanently.</p>}
  {error&&<div role="alert" className="notice error">{error}<button onClick={()=>setError('')} aria-label="Dismiss error">×</button></div>}
  <div className={`browser ${route.item?'has-detail':''}`}><section className="entry-list" aria-label="Collection entries" aria-busy={busy}>
   <LibrarySelection rows={items}/>
   {items.length>0&&<div className="list-heading"><span>Title / edition</span><span>{statusHeading}</span></div>}
   {!items.length&&!busy&&!listFailed&&summaryState==='ready'?<EmptyState search={search||(filter!=='all'?'filtered':'')} noCollections={props.noCollections} canAdminister={canAdminister} canCurate={canAddHere} nouns={libraryType?.nouns.entry.many} onCreate={props.onCreateCollection} onAdd={props.onAdd}/>
   :items.map(item=><LibraryRowView key={item.id} item={item} collectionTypes={collectionTypes} selected={selected?.id===item.id} expanded={route.item===item.id} onSelect={()=>onNavigate({item:item.id})} onOpenFiles={curation&&item.can_edit&&!item.deleted?()=>props.onOpenEntry(item.id,'files',item.collection_id):undefined}/>)}
   {listFailed&&<div className="empty"><h2>Entries could not be loaded</h2><button onClick={()=>setLocalRefresh(v=>v+1)}>Retry loading entries</button></div>}{cursor&&<MoreButton className="load-more" loading={busy} loadingText="Loading entries…" onClick={()=>{if(cursor&&!busy)props.onPages(pages+1);}}>Load more</MoreButton>}{busy&&<p role="status" className="muted">Loading entries…</p>}
  </section>
  {route.item&&<section ref={detailsRef} tabIndex={-1} className="detail-view" aria-label="Selected entry"><button className="back-to-results" onClick={props.onClose}>Back to results</button>{detailLoading&&<p role="status">{selected?.id===route.item?'Updating entry…':'Loading entry…'}</p>}{detailError&&<div role="alert" className="notice error">{detailError}<button onClick={()=>setDetailRetry(v=>v+1)}>Retry entry</button></div>}{selected?.id===route.item&&<Detail key={selected.id} refresh={refresh} item={selected} curation={curation} menu={entryMenuItems(selected,curation,props.menuHandlers(selected))} onTracksChanged={item=>setSelected(current=>current?.id===item.id?item:current)} onAddPartToList={(source,track)=>props.onAddPartToList(selected,source,track)} onOpen={tab=>props.onOpenEntry(selected.id,tab,selected.collection_id)} onActivity={()=>props.onActivity(selected.id)} onClose={props.onClose} onSessionExpired={props.onSessionExpired}/>}</section>}</div>
 </>;
}

function EmptyState({search,noCollections,canAdminister,canCurate,nouns='entries',onCreate,onAdd}:{search:string;noCollections:boolean;canAdminister:boolean;canCurate:boolean;nouns?:string;onCreate:()=>void;onAdd:()=>void}){
 if(search)return <div className="empty"><span aria-hidden="true">▤</span><h2>No matching entries</h2></div>;
 if(noCollections&&canAdminister)return <div className="empty"><span aria-hidden="true">▤</span><h2>Start with a collection.</h2><button className="primary" onClick={onCreate}>Create collection</button></div>;
 if(noCollections)return <div className="empty"><span aria-hidden="true">▤</span><h2>No collections are visible.</h2><p>Ask a collection owner for access.</p></div>;
 if(canCurate)return <div className="empty"><span aria-hidden="true">▤</span><h2>Add your first {nouns}</h2><button className="primary" onClick={onAdd}>Add {nouns}</button></div>;
 return <div className="empty"><span aria-hidden="true">▤</span><h2>This collection is empty.</h2></div>;
}
