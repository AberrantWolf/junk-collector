import React,{useEffect,useRef,useState,api,requestErrorMessage,isApiRequestError} from '@collector/runtime';
import type {components} from './generated/api';
import InfoHelp from './info-help';
import DestinationChooser from './destination-chooser';
import {bytes} from './work-progress';
import MoreButton from './more-button';

type S=components['schemas'];
type Capture=S['PresentedCapture'];
type ArchiveRow=S['CaptureSummary'];
const archiveName=(capture:ArchiveRow)=>capture.name||'DVD archive';
type Item=S['PresentedItem'];
type Summary=S['ProcessingSummary'];
type Title={number:number;seconds:number;angles?:number;title_set:number;title_in_set:number;chapters:{number:number;seconds:number;first_cell:number}[];audio:{number:number;language?:string;format?:string;channels?:number}[];subtitles:{number:number;language?:string}[]};
type Inspection={inspection_error?:string;reader?:string;titles?:Title[];capture_maps?:{file_index:number;reported_finished_bytes:number;reported_unreadable_bytes:number;reported_unresolved_bytes:number;covers_image:boolean}[]};
type Props={collection:string;captureId?:string;canEdit:boolean;onOpen:(id:string)=>void;onWatch:(id:string)=>void;onChanged:()=>void;onSessionExpired:()=>void};

const captureName=(capture:Capture)=>capture.representations.flatMap(rep=>rep.files).find(file=>/\.iso$/i.test(file.name)||/video_ts\.ifo$/i.test(file.name))?.name||capture.representations[0]?.files[0]?.name||'DVD archive';
function duration(seconds:number){
 const whole=Math.round(seconds);
 return [Math.floor(whole/3600),Math.floor(whole/60)%60,whole%60]
  .map(value=>String(value).padStart(2,'0')).join(':');
}
const inspectionPlan=(capture:string,representation:string,signal:AbortSignal)=>api<S['ScanPlan']>(
 '/captures/'+capture+'/operations/plan',{method:'POST',signal,body:JSON.stringify({operation:'org.junk.video.dvd-structure',operation_version:1,representation_id:representation,snapshot_id:null,selection:{}})},
);
function layout(result:Inspection|undefined){
 if(result?.inspection_error||!result?.titles?.length)return null;
 return JSON.stringify(result.titles.map(title=>[
  title.number,title.seconds,title.angles,title.chapters.map(chapter=>[chapter.number,chapter.seconds,chapter.first_cell]),
  title.audio.map(track=>[track.number,track.language,track.format,track.channels]),
  title.subtitles.map(track=>[track.number,track.language]),
 ]));
}

export default function VideoArchives({collection,captureId,canEdit,onOpen,onWatch,onChanged,onSessionExpired}:Props){
 const [captures,setCaptures]=useState<ArchiveRow[]>([]),[cursor,setCursor]=useState<string|null>(null),[capture,setCapture]=useState<Capture>(),[results,setResults]=useState<Summary[]>([]),[error,setError]=useState(''),[busy,setBusy]=useState(false),[tick,setTick]=useState(0);
 const [physical,setPhysical]=useState<S['CaptureAssociation']>({item_id:null,specimen_id:null,component_id:null,carrier_id:null});
 const [inspectionPlans,setInspectionPlans]=useState<Record<string,S['ScanPlan']>>({});
 const [inspectionTick,setInspectionTick]=useState(0);
 const [queuedInspection,setQueuedInspection]=useState<string>();
 const [originalInspection,setOriginalInspection]=useState<{source:string;value:Inspection}>();
 const [removedEntry,setRemovedEntry]=useState(false);
 const [destination,setDestination]=useState<Item|null>(null),[source,setSource]=useState(''),[method,setMethod]=useState('same_disc_unknown_method'),[notice,setNotice]=useState('');
 const lifetime=useRef(new AbortController());
 const pending=useRef<{key:string;body:string}|undefined>(undefined);
 function fail(value:unknown,signal:AbortSignal){if(signal.aborted)return;if(isApiRequestError(value)&&value.status===401)onSessionExpired();else setError(requestErrorMessage(value));}
 useEffect(()=>{
  const controller=new AbortController();lifetime.current=controller;
  setCapture(undefined);setCaptures([]);setCursor(null);setResults([]);setError('');
  const signal=controller.signal;
  async function load(){
   const page=await api<S['Page_CaptureSummary']>('/collections/'+collection+'/captures',{signal});
   signal.throwIfAborted();setCaptures(page.items);setCursor(page.next_cursor||null);
   if(captureId){
    const value=await api<Capture>('/captures/'+captureId,{signal});
    if(value.collection_id!==collection)throw new Error('Archive belongs to another collection.');
    const item=value.association.item_id?await api<Item>('/items/'+value.association.item_id,{signal}):null;
    signal.throwIfAborted();
    setDestination(item);setRemovedEntry(item?.deleted===true);
    setPhysical(value.association);setSource(value.supplied_source?.representation_id||'');
    setMethod(value.supplied_source?.method||'same_disc_unknown_method');setCapture(value);
   }
  }
  void load().catch(error=>fail(error,signal));
  return()=>controller.abort();
 },[collection,captureId,tick]);
 useEffect(()=>{
  if(!capture||!canEdit){setInspectionPlans({});setResults([]);return;}
  const controller=new AbortController();
  const signal=controller.signal;
  let timer:ReturnType<typeof setTimeout>|undefined;
  async function pollInspection(value:Capture){
   if(signal.aborted)return;
   try{
    const pages=await Promise.all(value.representations.map(rep=>inspectionPlan(value.id,rep.id,signal).then(plan=>[rep.id,plan] as const)));
    signal.throwIfAborted();
    setInspectionPlans(Object.fromEntries(pages));
    setQueuedInspection(undefined);
    setResults(pages.flatMap(([,plan])=>plan.result?[plan.result]:[]));
    // Keep checking only while an inspection is waiting or running.
    if(pages.some(([,plan])=>plan.state==='running'||plan.state==='cancelling'||!!plan.job&&['queued','running','cancel_requested'].includes(plan.job.state)))
     timer=setTimeout(()=>void pollInspection(value),2500);
   }catch(e){if(!signal.aborted){fail(e,signal);setQueuedInspection(undefined);}}
  }
  void pollInspection(capture);
  return()=>{controller.abort();if(timer)clearTimeout(timer);};
 },[capture,canEdit,inspectionTick]);
 const original=captures.find(value=>value.representation_ids.includes(source));
 useEffect(()=>{
  setOriginalInspection(undefined);
  if(!canEdit||!original||!source)return;
  const controller=new AbortController();
  void inspectionPlan(original.id,source,controller.signal).then(plan=>{
   if(!controller.signal.aborted&&plan.result?.current)setOriginalInspection({source,value:plan.result.result as Inspection});
  }).catch(()=>{ /* A comparison requires an accessible inspection for both sources. */ });
  return()=>controller.abort();
 },[canEdit,original?.id,source,tick]);
 async function more(){
  if(!cursor||busy)return;const signal=lifetime.current.signal;setBusy(true);
  try{const page=await api<S['Page_CaptureSummary']>('/collections/'+collection+'/captures?cursor='+encodeURIComponent(cursor),{signal});signal.throwIfAborted();setCaptures(values=>[...values,...page.items]);setCursor(page.next_cursor||null);}catch(e){fail(e,signal);}finally{if(!signal.aborted)setBusy(false);}
 }
 async function save(){
  if(!capture||busy)return;
  const signal=lifetime.current.signal;
  const body=JSON.stringify({expected_revision:capture.revision,command:{collection_id:collection,association:{...physical,item_id:destination?.id||null},supplied_source:source?{representation_id:source,method}:null}});
  if(pending.current?.body!==body)pending.current={body,key:crypto.randomUUID()};
  setBusy(true);setError('');
  try{
   await api('/captures/'+capture.id,{method:'PUT',signal,headers:{'Idempotency-Key':pending.current.key},body});
   signal.throwIfAborted();pending.current=undefined;setNotice('Archive updated.');setTick(v=>v+1);onChanged();
  }catch(e){fail(e,signal);}finally{if(!signal.aborted)setBusy(false);}
 }
 async function inspect(representation:string){
  if(!capture||busy||queuedInspection)return;const signal=lifetime.current.signal;setBusy(true);setError('');
  try{
   await api('/captures/'+capture.id+'/operations',{method:'POST',signal,headers:{'Idempotency-Key':crypto.randomUUID()},body:JSON.stringify({operation:'org.junk.video.dvd-structure',operation_version:1,representation_id:representation,snapshot_id:null,selection:{}})});
   signal.throwIfAborted();setQueuedInspection(representation);setNotice('Inspection queued.');setInspectionTick(v=>v+1);
  }catch(e){fail(e,signal);}finally{if(!signal.aborted)setBusy(false);}
 }
 return <section aria-label="DVD archives" className="video-archives">
  {error&&<p role="alert" className="notice error">{error}{!capture&&<button disabled={busy} onClick={()=>setTick(v=>v+1)}>Retry loading</button>}</p>}
  {notice&&<p role="status">{notice}</p>}
  {captureId?<><button onClick={()=>onOpen('')}>Back to Add to library</button>{!capture?(!error&&<p role="status">Loading archive…</p>):<>
   <h2>{captureName(capture)}</h2>{!removedEntry&&<button onClick={()=>onWatch(capture.id)}>Watch archive</button>}
   <p>Original saved · {bytes(capture.representations.flatMap(rep=>rep.files).reduce((total,file)=>total+file.bytes,0))} <InfoHelp label="preservation">Recorded digests identify the saved bytes. Capture reports and structure inspection describe their own coverage.</InfoHelp></p>
   {capture.representations.map(rep=>{
    const observation=results.filter(result=>result.current&&result.source.scope==='representation'&&result.source.id===rep.id&&result.operation==='org.junk.video.dvd-structure').sort((a,b)=>b.created_at.localeCompare(a.created_at))[0];
    const inspection=observation?.result as Inspection|undefined;
    const state=inspectionPlans[rep.id];
    return <section key={rep.id}>
     {canEdit&&<div className="care-actions">{!removedEntry&&<button disabled={busy||!!queuedInspection||state?.state==='running'||state?.state==='cancelling'||!!state?.blockers?.length} onClick={()=>void inspect(rep.id)}>Inspect DVD</button>}<span>{inspection?.inspection_error?'Inspection needs attention':state?.job?.state==='failed'?'Inspection failed':state?.state==='running'?'Inspecting DVD…':state?.state==='cancelling'?'Cancelling inspection':observation?.support.support==='supported'?'Control files inspected':observation?'Inspection unavailable':'Not inspected'}</span><InfoHelp label="DVD inspection">Durations, languages and tracks are declared by the DVD control files. Video decoding and menus require playback support.</InfoHelp></div>}
     {inspection?.inspection_error&&<p role="alert" className="notice error">{inspection.inspection_error}</p>}
     {state?.job?.error&&<p role="alert" className="notice error">{state.job.error}</p>}
     {inspection?.capture_maps?.map(map=><p key={map.file_index}>{map.covers_image?'Read map covers image':'Read map covers a partial extent'} · {bytes(map.reported_unreadable_bytes)} unreadable · {bytes(map.reported_unresolved_bytes)} unresolved</p>)}
     {!!inspection?.titles?.length&&<div className="video-title-list">{inspection.titles.map(title=><details key={title.number}><summary>Title {title.number} · {duration(title.seconds)} · {title.chapters.length} chapters{(title.angles||0)>1?' · '+title.angles+' angles':''}</summary>
      <p>Title set {title.title_set} · title {title.title_in_set}</p>
      <ul>{title.audio.map(track=><li key={track.number}>Audio {track.number} · {track.language||'Unknown language'}{track.format?' · '+track.format:''}{track.channels?' · '+track.channels+(track.channels===1?' channel':' channels'):''}</li>)}
      {title.subtitles.map(track=><li key={track.number}>Subtitles {track.number} · {track.language||'Unknown language'}</li>)}</ul>
      <ol>{title.chapters.map(chapter=><li key={chapter.number}>{duration(chapter.seconds)} · cell {chapter.first_cell}</li>)}</ol>
     </details>)}</div>}
     <details><summary>Files &amp; capture evidence</summary>{removedEntry&&<p>Restore the entry to download its files.</p>}<ul>{rep.files.map(file=><li key={file.index}>{removedEntry?file.name:<a href={'/api/v1/captures/'+capture.id+'/representations/'+rep.id+'/'+file.index} download>{file.name}</a>} · {bytes(file.bytes)}{file.visibility==='curators'?' · Curators only':''}</li>)}</ul></details>
    </section>;
   })}
   {!!captures.filter(value=>capture.representations.some(rep=>rep.id===value.supplied_source?.representation_id)).length&&<details><summary>Related copies</summary>
    <ul>{captures.filter(value=>capture.representations.some(rep=>rep.id===value.supplied_source?.representation_id)).map(value=><li key={value.id}><button onClick={()=>onOpen(value.id)}>{archiveName(value)}</button></li>)}</ul>
   </details>}
   {canEdit&&<details><summary>Entry and supplied-copy link</summary>
    <DestinationChooser collectionId={collection} selected={destination} disabled={busy} emptyMode="unattached" onSelect={value=>{setDestination(value);setPhysical({item_id:value?.id||null,specimen_id:null,component_id:null,carrier_id:null});}}/>
    {destination&&<label>Physical disc<select value={physical.carrier_id||''} disabled={busy} onChange={event=>{
     const carrier=event.target.value;
     const owner=destination.specimens.flatMap(copy=>copy.components.map(component=>({copy,component}))).find(value=>value.component.carrier?.id===carrier);
     setPhysical({item_id:destination.id,specimen_id:owner?.copy.id||null,component_id:owner?.component.id||null,carrier_id:carrier||null});
    }}><option value="">Entry only</option>{destination.specimens.flatMap(copy=>copy.components.filter(component=>component.carrier).map(component=><option key={component.carrier!.id} value={component.carrier!.id}>{copy.label} / {component.label}</option>))}</select></label>}
    <label>Original archive<select value={source} disabled={busy} onChange={event=>setSource(event.target.value)}><option value="">No source link</option>{source&&!captures.some(value=>value.representation_ids.includes(source))&&<option value={source}>Saved source</option>}{captures.filter(value=>value.id!==capture.id).flatMap(value=>value.representation_ids.map(rep=><option key={rep} value={rep}>{archiveName(value)}</option>))}</select></label>
    {cursor&&<button disabled={busy} onClick={()=>void more()}>More source archives</button>}
    {!!source&&(()=>{
     const originalLayout=layout(originalInspection?.source===source?originalInspection.value:undefined);
     const copyLayout=layout(results.find(result=>result.current&&result.operation==='org.junk.video.dvd-structure')?.result as Inspection|undefined);
     return originalLayout&&copyLayout
      ? <p>{originalLayout===copyLayout?'Declared layouts agree':'Declared layouts differ'}</p>
      : <span>Layout comparison unavailable</span>;
    })()}
    {!!source&&<InfoHelp label="supplied copy link">This records your stated relationship. Each copy retains its own files, capture reports and inspection.</InfoHelp>}
    {!!source&&<label>How was this copy made?<select value={method} disabled={busy} onChange={event=>setMethod(event.target.value)}><option value="same_disc_unknown_method">Same disc, method unknown</option><option value="made_from_image">Made from this image</option><option value="same_physical_disc">Captured from the same physical disc</option></select></label>}
    <button disabled={busy} onClick={()=>void save()}>Save association</button>
   </details>}
  </>}</>:<><h2>DVD archives <InfoHelp label="DVD archives">Includes unattached captures. Open an archive to inspect it, attach it to an entry, or link a separately imported whole-disc copy.</InfoHelp></h2>
   <div className="video-archive-list">{captures.map(value=><button className="video-archive-row" key={value.id} onClick={()=>onOpen(value.id)}><span>{archiveName(value)}</span><span>{value.item_id?'Attached':'Unattached'}{value.supplied_source?' · Supplied copy':''}</span></button>)}</div>
   {!captures.length&&!error&&<p>No saved archives.</p>}
   {cursor&&<MoreButton loading={busy} loadingText="Loading archives…" onClick={()=>void more()}>More archives</MoreButton>}
  </>}
 </section>;
}
