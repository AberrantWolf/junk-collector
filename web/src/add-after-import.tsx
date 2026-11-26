import ImportFileTree from './import-file-tree';
import {audioFormat,compareImportFiles,freezeTrackOrder} from './import-file-order';
import MoreButton from './more-button';
import ImportAlbumEditor,{type AlbumTarget} from './import-album-editor';
import {ImportPreparation,importPreparation,type ImportPreparationChoice} from './audio-profiles';
import PurchaseFields from './purchase-fields';
import IngestStatus from './ingest-status';
import {presentationLabel} from './presentation-labels';
import React,{useEffect,useRef,useState,api,requestErrorMessage,isApiRequestError,retainUnchanged,collectionTypeOf,startUpload,updateUpload,finishUpload} from '@collector/runtime';
import type {components} from './generated/api';
import InboxPackageChooser from './inbox-package-chooser';
import ManualEntry from './manual-entry';
import DestinationChooser from './destination-chooser';
import {uploadPackage,type UploadProgress} from './package-upload';
import {loadDraft,saveDraft} from './intake-drafts';
import {UploadMeter,bytes} from './work-progress';
import {name,digitalPackage,ShowMore,type S,type Session,type Member,type Plan,type Package,type Item,type FolderLayout,type PendingManifest} from './add-model';
import type {ImportsState} from './library-imports';
import {transfers,originalFiles,transferBatch} from './add-upload';

// Add page after Start: the import's progress, resuming its upload, its packages, and the list of imports still running. Owned by chunk A4.
type IntakePage<T>={items:T[];next_cursor:string|null};
// Only batches still saving or running are listed here; finished work and its
// results are in Review.
export function SavedImports({collection,onOpen,onReview,onSessionExpired}:{collection:string;onOpen:(session:Session)=>void;onReview:()=>void;onSessionExpired:()=>void}){
 const [page,setPage]=useState<IntakePage<Session>>();
 const [loading,setLoading]=useState(true);
 const [error,setError]=useState('');
 const request=useRef<AbortController|null>(null);

 async function load(cursor?:string){
  if(request.current)return;
  const controller=new AbortController();request.current=controller;
  const {signal}=controller;
  const params=new URLSearchParams({limit:'50'});
  if(collection)params.set('collection_id',collection);
  if(cursor)params.set('cursor',cursor);
  setLoading(true);setError('');
  try{
   const next=await api<IntakePage<Session>>(`/intakes?${params}`,{signal});
   setPage(previous=>({items:cursor?[...(previous?.items||[]),...next.items]:next.items,next_cursor:next.next_cursor}));
  }catch(error){
   if(signal.aborted)return;
   if(isApiRequestError(error)&&error.code==='unauthenticated')onSessionExpired();
   else setError(requestErrorMessage(error));
  }finally{
   if(request.current===controller)request.current=null;
   if(!signal.aborted)setLoading(false);
  }
 }
 useEffect(()=>{
  void load();
  return()=>{request.current?.abort();request.current=null;};
 },[]);
 const unfinished=page?.items.filter(session=>!['completed','cancelled'].includes(session.state));
 return <section aria-label="Unfinished imports">
  <h2>Unfinished imports</h2>
  {page&&!unfinished?.length&&<p className="muted">{page.next_cursor?'None of the newest imports are still running; older ones may be.':'No imports are still running.'} <button onClick={onReview}>See finished imports in Review</button></p>}
  <div className="striped-imports" aria-busy={loading}>{unfinished?.map(session=><button className="collection-row" key={session.id} onClick={()=>onOpen(session)}>
   <span className="row-text"><strong>{new Date(session.created_at).toLocaleString()} · {session.package_count} packages</strong>
   <small>{presentationLabel(session.state)} · {session.preserved} originals saved · {session.needs_attention} need attention</small></span>
  </button>)}</div>
  {error&&<p role="alert" className="notice error">{error} {!page&&<button onClick={()=>void load()}>Retry loading imports</button>}</p>}
  {!page&&loading&&<p role="status">Loading saved imports…</p>}
  {page?.next_cursor&&<MoreButton loading={loading} loadingText="Loading imports…" onClick={()=>void load(page.next_cursor!)}>More imports</MoreButton>}
 </section>;
}

function albumTarget(member:Member):AlbumTarget|undefined{
 const item=member.import;
 if(member.plan.music_actions_available&&item?.capture_revision!=null&&item.target_item_id){
  return {id:item.target_item_id,title:member.plan.default_title};
 }
}

function ImportedMembers({id,members,cursor,loading,busy,onMore,onChanged,onSessionExpired,children}:{
 id:string;members:Member[];cursor:string|null;loading:boolean;busy:boolean;onMore:()=>void;onChanged:()=>void;onSessionExpired:()=>void;
 children:(member:Member)=>React.ReactNode;
}){
 const [selection,setSelection]=useState(new Set<string>());
 const [all,setAll]=useState(false);
 const [editor,setEditor]=useState<AlbumTarget[]>();
 const [preparing,setPreparing]=useState(false);
 const [error,setError]=useState('');
 const selectAll=useRef<HTMLInputElement>(null);
 const editButton=useRef<HTMLButtonElement>(null);
 const request=useRef<AbortController|null>(null);
 useEffect(()=>()=>request.current?.abort(),[]);
 const selected=(id:string)=>all!==selection.has(id);
 const selectable=members.some(member=>albumTarget(member));
 const hasSelection=members.some(member=>{const album=albumTarget(member);return album&&selected(album.id);});
 const locked=busy||preparing||!!editor;
 useEffect(()=>{if(selectAll.current)selectAll.current.indeterminate=selection.size>0;},[selection,selectable]);

 async function openEditor(){
  if(request.current)return;
  const controller=new AbortController();request.current=controller;
  const {signal}=controller;
  const albums=new Map<string,AlbumTarget>();
  const add=(rows:Member[])=>{
   for(const member of rows){
    const album=albumTarget(member);
    if(album&&selected(album.id)&&!albums.has(album.id))albums.set(album.id,album);
   }
  };
  setPreparing(true);setError('');
  try{
   add(members);
   let next=all?cursor:null;
   while(next){
    const page:IntakePage<Member>=await api(`/intakes/${id}/members?limit=32&cursor=${next}`,{signal});
    add(page.items);next=page.next_cursor;
   }
   if(albums.size)setEditor([...albums.values()]);
   else setError('No albums selected.');
  }catch(error){
   if(signal.aborted)return;
   if(isApiRequestError(error)&&error.code==='unauthenticated')onSessionExpired();
   else setError(requestErrorMessage(error));
  }finally{
   request.current=null;
   if(!signal.aborted)setPreparing(false);
  }
 }

 return <>
  {selectable&&<div className="intake-selection">
   <label className="intake-select"><input ref={selectAll} type="checkbox" checked={all&&!selection.size} disabled={locked} onChange={()=>{
    setAll(!all||selection.size>0);setSelection(new Set());
   }}/> Select all imported albums</label>
   <button ref={editButton} disabled={locked||(!hasSelection&&!(all&&cursor))} onClick={()=>void openEditor()}>Edit selected</button>
   {preparing&&<span role="status">Finding selected albums…</span>}
  </div>}
  {error&&<p role="alert" className="notice error">{error}</p>}
  <div className="intake-members striped-imports" aria-busy={loading}>{members.map(member=>{
   const album=albumTarget(member);
   return <div className="care-row" key={member.position}>
    {album&&<label className="intake-select"><input type="checkbox" aria-label={`Select ${album.title}`} checked={selected(album.id)} disabled={locked}
     onChange={event=>{const checked=event.target.checked;setSelection(current=>{
      const next=new Set(current);if(checked!==all)next.add(album.id);else next.delete(album.id);return next;
     });}}/></label>}
    {children(member)}
   </div>;
  })}</div>
  {cursor&&<MoreButton loading={loading} loadingText="Loading packages…" disabled={locked} onClick={onMore}>More packages</MoreButton>}
  {editor&&<ImportAlbumEditor albums={editor} onClose={()=>{setEditor(undefined);requestAnimationFrame(()=>editButton.current?.focus());}} onChanged={onChanged} onSessionExpired={onSessionExpired}/>}
 </>;
}


export function AfterImport({state}:{state:ImportsState}){
 const {userId,collection,itemId,attach,collections,onQuery,onReview,onChanged,onSessionExpired,session,setSession,admissionJob,setAdmissionJob,members,setMembers,cursor,setCursor,error,setError,busy,setBusy,tick,setTick,files,setFiles,packages,setPackages,plans,setPlans,unassigned,setUnassigned,unassignedPage,setUnassignedPage,automatic,setAutomatic,audioChoice,setAudioChoice,opusReview,setOpusReview,source,setSource,manual,setManual,inboxes,setInboxes,label,setLabel,selectedInbox,setSelectedInbox,pageCount,setPageCount,hydrated,setHydrated,pending,setPending,destination,setDestination,transfer,setTransfer,problems,setProblems,suggestions,setSuggestions,suggestionBox,suggestionList,folderLayout,setFolderLayout,expanded,setExpanded,readyLimit,setReadyLimit,preserveOnly,setPreserveOnly,reviewVersion,setReviewVersion,loadingMembers,setLoadingMembers,loadedPages,setLoadedPages,musicCollection,scope,draftKey,pendingKey,opusDefault,sourceBusy,reviewLocked,fail,mutate,draft,savedDraft,setSavedDraft,reviewedPackages,needsReviewedFiles,reviewedFolder,reselectReviewedFiles,replaceReview,applySuggestion,dismissSuggestion,chooseFiles,previewInbox,chooseAnchor,groupTitle,missingAlbumSelection,missingCopy,needsDecision,decisionPositions,readyPositions,reviewedPackage,start,choices,musicChoices,reviewingAudioOutsideMusic,currentCollection,memberRow}=state;if(!session)return null;
 return <><><button onClick={()=>onQuery({item:''})}>Back to Add to library</button><button className="primary" onClick={()=>onReview({tab:'progress',intake:itemId})}>Follow this import in Review</button>{session?.id===itemId&&<><h2>Import · {session.package_count} of {session.expected_packages} packages saved</h2><p>{presentationLabel(session.state)} · {session.preserved} originals saved · {session.admitted} accepted · {session.needs_attention} need attention</p>{session.state==='draft'&&<><p>This draft is saved. {session.package_count<session.expected_packages?'The import list is still saving. Resume saving first.':'Review its package pages before starting.'}</p>{pending?.id===session.id&&<button disabled={busy} onClick={()=>void start()}>Resume saving and start import</button>}<button disabled={busy||!session.package_count||session.package_count!==session.expected_packages||session.file_count!==session.expected_files} onClick={()=>void mutate(async()=>{setSession(await api<Session>(`/intakes/${session.id}/start`,{method:'POST',body:JSON.stringify({expected_revision:session.revision})}));setTick(v=>v+1);})}>Start saved import</button></>}{!['completed','cancelled'].includes(session.state)&&<button disabled={busy} onClick={()=>void mutate(async()=>{setSession(await api<Session>(`/intakes/${session.id}/cancel`,{method:'POST'}));transfers.get(userId+':'+session.id)?.controller.abort();})}>Cancel remaining work</button>}{admissionJob?.state==='failed'&&<p role="alert" className="notice error">Could not start some imports: {admissionJob.error}. Accepted packages and their originals remain available. {admissionJob.retryable&&<button disabled={busy} onClick={()=>void mutate(async()=>{await api(`/jobs/${admissionJob.id}/retry`,{method:'POST'});setTick(v=>v+1);})}>Retry remaining imports</button>}</p>}{transfer?.progress&&<UploadMeter value={transfer.progress}/>}{transfer?.error&&<p role="alert" className="notice error">{transfer.error}</p>}{(transfer?.running||!['completed','cancelled','cancelling'].includes(session.state)&&members.some(m=>m.plan.source.kind==='browser'&&(!m.import_id&&!m.error||m.import?.permissions.can_resume_upload)))&&<><p className="notice">Keep this window open until the upload finishes.</p><label>Reselect folder to resume upload<input type="file" multiple {...{webkitdirectory:''}} onChange={e=>{const f=Array.from(e.target.files||[]);originalFiles.set(userId+':'+session.id,f);void transferBatch(userId,session.id,f);setTick(v=>v+1);}}/></label><label>Reselect files to resume upload<input type="file" multiple onChange={e=>{const f=Array.from(e.target.files||[]);originalFiles.set(userId+':'+session.id,f);void transferBatch(userId,session.id,f);setTick(v=>v+1);}}/></label><button disabled={transfer?.running||!originalFiles.has(userId+':'+session.id)} onClick={()=>{void transferBatch(userId,session.id,originalFiles.get(userId+':'+session.id)!);setTick(v=>v+1);}}>Resume selected files</button></>}
{problems.items.length>0&&<section className="review-group intake-problems" aria-label="Packages that need you"><h3>Needs you</h3><div className="intake-members striped-imports">{problems.items.map(m=><div className="care-row" key={m.position}>{memberRow(m)}</div>)}</div>{problems.more&&<p><button onClick={()=>onReview({tab:'needs',intake:session.id})}>See all problems in Review</button></p>}</section>}
<ImportedMembers key={session.id} id={session.id} members={members} cursor={cursor} loading={loadingMembers} busy={busy}
  onMore={()=>{setError('');setLoadingMembers(true);setPageCount(loadedPages+1);setTick(value=>value+1);}}
  onChanged={onChanged} onSessionExpired={onSessionExpired}>{memberRow}</ImportedMembers></>}</></>;
}
