import React,{useEffect,useRef,useState,api,isApiRequestError,requestErrorMessage,useOperationScope} from './runtime';
import type {components} from './generated/api';
import {dvdQuery} from './dvd-stream';
import {trackLabel} from './dvd-tracks';
import {useVideoPositions,type DvdTarget,type DvdTracks,type FileTarget,type VideoSession} from './video-session';

type S=components['schemas'];
type Title=S['DvdTitle'];
type Saved=S['DvdSavedSelection'];
type Catalog=S['DvdPlaybackCatalog'];
type Props={
 collection:string; captureId:string; canCurate:boolean; onOpen:(id:string)=>void;
 playback:VideoSession; hidden:boolean; onSessionExpired:()=>void;
};
const name=(value:string)=>value.split('/').at(-1)||value;
const duration=(seconds:number)=>Math.floor(seconds/60)+':'+String(Math.floor(seconds%60)).padStart(2,'0');

export default function VideoLibrary(props:Props){
 return <section aria-label="Video archives" hidden={props.hidden}>
  {props.captureId?<CapturePlayback key={props.captureId} {...props}/>:<VideoCaptures key={props.collection} {...props}/>}
 </section>;
}

function VideoCaptures({collection,onOpen,onSessionExpired}:Props){
 const [rows,setRows]=useState<S['CaptureSummary'][]>([]);
 const [cursor,setCursor]=useState<string|null>(null);
 const [busy,setBusy]=useState(true);
 const [error,setError]=useState('');
 const [retry,setRetry]=useState(0);
 const scope=useOperationScope(collection);
 function load(after:string|null){
  setBusy(true);
  setError('');
  void scope.run(attempt=>api<S['Page_CaptureSummary']>('/collections/'+collection+'/captures?'+new URLSearchParams(after?{cursor:after}:{}),{signal:attempt.signal}),{
   success:page=>{setRows(previous=>after?[...previous,...page.items]:page.items);setCursor(page.next_cursor||null);},
   failure:cause=>{setError(requestErrorMessage(cause));if(isApiRequestError(cause)&&cause.status===401)onSessionExpired();},
   settled:()=>setBusy(false),
  });
 }
 useEffect(()=>{if(collection)load(null);},[collection,retry]);
 if(!collection)return <p>Choose a Video collection to browse its archives.</p>;
 return <>
  {error&&<p role="alert" className="notice error">{error} <button onClick={()=>cursor?load(cursor):setRetry(value=>value+1)}>Retry</button></p>}
  {busy&&!rows.length&&<p role="status">Loading video archives…</p>}
  {!busy&&!error&&!rows.length&&<p>No video archives in this collection.</p>}
  <ul className="video-sources">{rows.map(row=><li key={row.id}>
   <button onClick={()=>onOpen(row.id)}>{row.name||'Video archive'}</button>
   {row.supplied_source&&<small>Supplied copy</small>}
  </li>)}</ul>
  {cursor&&<button disabled={busy} onClick={()=>load(cursor)}>More archives</button>}
 </>;
}

function CapturePlayback({collection,captureId,playback,canCurate,onOpen,onSessionExpired}:Props){
 useVideoPositions(playback);
 const [capture,setCapture]=useState<S['PresentedCapture']>();
 const [related,setRelated]=useState<S['CaptureSummary'][]>([]);
 const [relatedError,setRelatedError]=useState('');
 const [error,setError]=useState('');
 const [retry,setRetry]=useState(0);
 const expired=useRef(onSessionExpired);
 expired.current=onSessionExpired;
 useEffect(()=>{
  const controller=new AbortController();
  setError('');
  void api<S['PresentedCapture']>('/captures/'+captureId,{signal:controller.signal}).then(value=>{
   if(value.collection_id!==collection)throw new Error('Open this archive from its Video collection.');
   if(!controller.signal.aborted)setCapture(value);
  }).catch(cause=>{
   if(controller.signal.aborted)return;
   setError(requestErrorMessage(cause));
   if(isApiRequestError(cause)&&cause.status===401)expired.current();
  });
  return()=>controller.abort();
 },[captureId,collection,retry]);
 useEffect(()=>{
  if(!capture)return;
  const controller=new AbortController();
  const local=new Set(capture.representations.map(rep=>rep.id));
  const original=capture.supplied_source?.representation_id;
  async function copies(){
   const matches:S['CaptureSummary'][]=[];
   let cursor:string|null=null;
   do{
    const page:S['Page_CaptureSummary']=await api('/collections/'+collection+'/captures?'+new URLSearchParams(cursor?{cursor}:{}),{signal:controller.signal});
    matches.push(...page.items.filter(row=>row.id!==captureId&&(
     row.representation_ids.some(rep=>rep===original)||(row.supplied_source&&local.has(row.supplied_source.representation_id))
    )));
    cursor=page.next_cursor||null;
    // This is ancillary navigation. Keep a large collection's archive list responsive.
   }while(cursor&&matches.length<20&&!controller.signal.aborted);
   if(!controller.signal.aborted)setRelated(matches);
  }
  void copies().catch(cause=>{if(!controller.signal.aborted)setRelatedError(requestErrorMessage(cause));});
  return()=>controller.abort();
 },[capture,collection,captureId]);
 return <>
  <button onClick={()=>onOpen('')}>Back to video archives</button>
  {error&&<p className="notice error" role="alert">{error} <button onClick={()=>setRetry(value=>value+1)}>Retry</button></p>}
  {!capture&&!error&&<p role="status">Loading archive…</p>}
  {capture?.representations.map(rep=>{
   const base='/api/v1/captures/'+capture.id+'/video/'+rep.id;
   const dvd=rep.files.find(file=>/\.iso$|(?:^|\/)VIDEO_TS\.IFO$/i.test(file.name));
   const files=rep.files.filter(file=>/\.(mp4|webm)$/i.test(file.name));
   return <section key={rep.id} className="video-source">
    {dvd&&<DvdTitles base={base} revision={capture.revision} label={name(dvd.name).toUpperCase()==='VIDEO_TS.IFO'?dvd.name.split('/').at(-3)||'DVD folder':name(dvd.name)}
     representation={rep.id} collection={collection} capture={capture.id} playback={playback} canCurate={canCurate} onSessionExpired={onSessionExpired}/>}
    {files.map(file=>{
     const target:FileTarget={kind:'file',collection,capture:capture.id,title:name(file.name),base,
      url:base+'/files/'+file.index,mediaType:/\.mp4$/i.test(file.name)?'video/mp4':'video/webm'};
     return <div className="video-file" key={file.index}><strong>{target.title}</strong><div>
      <button className="primary" onClick={()=>playback.watch(target)}>Watch</button>
      {playback.position(target)>0&&<button onClick={()=>playback.watch(target,true)}>Resume at {duration(playback.position(target))}</button>}
     </div></div>;
    })}
    {!dvd&&!files.length&&<p>No playable DVD, MP4 or WebM files in this representation.</p>}
   </section>;
  })}
  {!!related.length&&<details><summary>Related copies</summary><ul className="video-sources">{related.map(row=><li key={row.id}><button onClick={()=>onOpen(row.id)}>{row.name||'Video archive'}</button></li>)}</ul></details>}
  {relatedError&&<p role="status">{relatedError}</p>}
 </>;
}

function DvdTitles({base,label,collection,capture,representation,playback,canCurate,onSessionExpired}:{
 base:string;revision:number;label:string;collection:string;capture:string;representation:string;
 playback:VideoSession;canCurate:boolean;onSessionExpired:()=>void;
}){
 useVideoPositions(playback);
 const [catalog,setCatalog]=useState<Catalog>();
 const [titleNo,setTitle]=useState(0);
 const [savedId,setSavedId]=useState<string>();
 const [first,setFirst]=useState(1);
 const [last,setLast]=useState(1);
 const [angle,setAngle]=useState(1);
 const [audio,setAudio]=useState<number>();
 const [subtitle,setSubtitle]=useState<number>();
 const [tracks,setTracks]=useState<{key:string;value:DvdTracks}>();
 const [error,setError]=useState('');
 const [trackError,setTrackError]=useState('');
 const [trackRetry,setTrackRetry]=useState(0);
 const [retry,setRetry]=useState(0);
 const [labelDraft,setLabelDraft]=useState('');
 const [saving,setSaving]=useState(false);
 const [savedNotice,setSavedNotice]=useState('');
 const [savedError,setSavedError]=useState('');
 const receipt=useRef<{body:string;key:string}|undefined>(undefined);
 const title=catalog?.titles.find(row=>row.number===titleNo);
 const query=catalog&&title?dvdQuery(catalog.revision,title.number,first,last,angle).toString():'';
 const currentTracks=tracks?.key===query?tracks?.value:undefined;
 const catalogScope=useOperationScope(base);
 const trackScope=useOperationScope(base+'/'+query);
 const saveScope=useOperationScope(base);
 function expire(cause:unknown){
  if(isApiRequestError(cause)&&cause.status===401)onSessionExpired();
 }
 function choose(value:Title){
  setSavedId(undefined);
  setTitle(value.number);
  setFirst(value.chapters[0]?.number||1);
  setLast(value.chapters.at(-1)?.number||1);
  setAngle(1);setAudio(undefined);setSubtitle(undefined);
 }
 useEffect(()=>{
  setError('');
  void catalogScope.run(attempt=>api<Catalog>(base.replace('/api/v1','')+'/titles',{signal:attempt.signal}),{
   success:result=>{setCatalog(result);if(!titleNo&&result.titles.length)choose(result.titles[0]);},
   failure:cause=>{setError(requestErrorMessage(cause));expire(cause);},
  });
 },[base,retry]);
 useEffect(()=>{
  if(!query||!title?.chapters.length)return;
  setTrackError('');
  setTracks(undefined);
  void trackScope.run(attempt=>api<DvdTracks>(base.replace('/api/v1','')+'/tracks?'+query,{signal:attempt.signal}),{
   success:value=>{setTracks({key:query,value});},
   failure:cause=>{setTrackError(requestErrorMessage(cause));expire(cause);},
  });
 },[base,query,trackRetry]);

 const chapters=title?.chapters.filter(chapter=>chapter.number>=first&&chapter.number<=last)||[];
 const availableAudio=currentTracks?.audio.find(track=>track.id===audio)?.id??currentTracks?.audio[0]?.id;
 const availableSubtitle=currentTracks?.subtitles.find(track=>track.id===subtitle)?.id;
 const changedTracks=(audio!==undefined&&audio!==availableAudio)||(subtitle!==undefined&&subtitle!==availableSubtitle);
 const savedChoice=catalog?.selections.find(saved=>saved.id===savedId&&saved.range.title===titleNo&&
  saved.range.first===first&&saved.range.last===last&&saved.range.angle===angle&&
  (saved.audio??undefined)===availableAudio&&(saved.subtitle??undefined)===availableSubtitle);
 const target: DvdTarget|undefined=title&&catalog&&chapters.length&&currentTracks?{
  kind:'dvd',base,capture,collection,title:savedChoice?.label||label+' · Title '+title.number,revision:catalog.revision,
  number:title.number,chapters,angle,tracks:currentTracks,audio:availableAudio,subtitle:availableSubtitle,preview:false,
 }:undefined;
 function restore(saved:Saved){
  setSavedId(saved.id);
  setTitle(saved.range.title);setFirst(saved.range.first);setLast(saved.range.last);setAngle(saved.range.angle);
  setAudio(saved.audio??undefined);setSubtitle(saved.subtitle??undefined);
  setSavedNotice(saved.label);
 }
 function save(event:React.FormEvent){
  event.preventDefault();
  if(!target||!labelDraft.trim()||saving)return;
  const body=JSON.stringify({expected_revision:target.revision,label:labelDraft.trim(),range:{title:target.number,first,last,angle},audio:target.audio,subtitle:target.subtitle});
  if(receipt.current?.body!==body)receipt.current={body,key:crypto.randomUUID()};
  setSaving(true);setSavedError('');
  void saveScope.run(attempt=>api(base.replace('/api/v1','')+'/selections',{
   method:'POST',body,signal:attempt.signal,headers:{'Idempotency-Key':receipt.current!.key},
  }),{
   success:()=>{receipt.current=undefined;setSavedNotice(labelDraft.trim()+' saved');setLabelDraft('');setRetry(value=>value+1);},
   failure:cause=>{setSavedError(requestErrorMessage(cause));expire(cause);},
   settled:()=>setSaving(false),
  });
 }
 return <>
  <h2>{label}</h2>
  {error&&<p role="alert" className="notice error">{error} <button onClick={()=>setRetry(value=>value+1)}>Retry titles</button></p>}
  {!catalog&&!error&&<p role="status">Loading titles…</p>}
  {catalog&&<div className="dvd-picker">
   <div>
    {!!catalog.selections?.length&&<><h3>Saved selections</h3><ul>{catalog.selections.map(saved=><li key={saved.id}><button onClick={()=>restore(saved)}>{saved.label}</button></li>)}</ul></>}
    <fieldset><legend>Titles</legend>{catalog.titles.map(value=><label key={value.number}>
     <input name={'dvd-'+representation} type="radio" checked={value.number===titleNo} onChange={()=>choose(value)}/>
     <span><strong>Title {value.number}</strong><small>{duration(value.seconds)} · {value.chapters.length} chapters</small></span>
    </label>)}</fieldset>
   </div>
   <div>
    {title?<><h3>Title {title.number}</h3>
     <div className="video-options">
      <label>Start chapter<select value={first} onChange={event=>{const value=Number(event.target.value);setFirst(value);if(value>last)setLast(value);}}>{title.chapters.map(chapter=><option key={chapter.number} value={chapter.number}>{chapter.number} · {duration(chapter.seconds)}</option>)}</select></label>
      <label>End chapter<select value={last} onChange={event=>setLast(Number(event.target.value))}>{title.chapters.filter(chapter=>chapter.number>=first).map(chapter=><option key={chapter.number} value={chapter.number}>{chapter.number}</option>)}</select></label>
      {(title.angles||1)>1&&<label>Angle<select value={angle} onChange={event=>setAngle(Number(event.target.value))}>{Array.from({length:title.angles!},(_,index)=><option key={index} value={index+1}>{index+1}</option>)}</select></label>}
      {!!currentTracks?.audio.length&&<label>Audio<select aria-label="Audio" value={availableAudio} onChange={event=>setAudio(Number(event.target.value))}>{currentTracks.audio.map((track,index)=><option key={track.id} value={track.id}>{trackLabel(track,index)}</option>)}</select></label>}
      {!!currentTracks?.subtitles.length&&<label>Subtitles<select aria-label="Subtitles" value={availableSubtitle??''} onChange={event=>setSubtitle(event.target.value?Number(event.target.value):undefined)}><option value="">Off</option>{currentTracks.subtitles.map((track,index)=><option key={track.id} value={track.id}>{trackLabel(track,index)}</option>)}</select></label>}
     </div>
     {trackError&&<p role="alert" className="notice error">{trackError} <button onClick={()=>setTrackRetry(value=>value+1)}>Retry tracks</button></p>}
     {!trackError&&!currentTracks&&!!chapters.length&&<p role="status">Reading tracks…</p>}
     {!chapters.length&&<p role="alert">This title has no readable chapter range.</p>}
     {currentTracks&&changedTracks&&<p role="alert">A selected track is unavailable in this range. <button onClick={()=>{setAudio(availableAudio);setSubtitle(availableSubtitle);}}>Use available tracks</button></p>}
     <div className="video-actions">
      <button disabled={!target||changedTracks} onClick={()=>target&&playback.watch({...target,preview:true})}>Preview</button>
      <button className="primary" disabled={!target||changedTracks} onClick={()=>target&&playback.watch(target)}>Watch</button>
      {target&&playback.position(target)>0&&<button disabled={changedTracks} onClick={()=>playback.watch(target,true)}>Resume at {duration(playback.position(target))}</button>}
     </div>
     {canCurate&&target&&!changedTracks&&<details className="save-dvd-selection"><summary>Save selection</summary>
      <form onSubmit={save}><label>Name <input value={labelDraft} maxLength={120} required onChange={event=>setLabelDraft(event.target.value)}/></label>
       <button disabled={saving}>{saving?'Saving…':'Save'}</button></form>
     </details>}
     {savedNotice&&<p role="status">{savedNotice}</p>}
     {savedError&&<p className="notice error" role="alert">{savedError}</p>}
    </>:<p role="alert">Choose a title to review this saved selection.</p>}
   </div>
  </div>}
 </>;
}
