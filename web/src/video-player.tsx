import React,{useEffect,useRef,useState,ApiRequestError,isApiRequestError,requestErrorMessage} from './runtime';
import {dvdMediaType,dvdPosition,streamDvd} from './dvd-stream';
import {useMediaSession,clearMediaSession} from './media-session';
import type {VideoSession,VideoTarget} from './video-session';
import {claimMediaFocus,releaseMediaFocus,useMediaFocus} from './media-dock';
import {trackLabel} from './dvd-tracks';

const time=(seconds:number)=>[Math.floor(seconds/60),String(Math.floor(seconds%60)).padStart(2,'0')].join(':');
type Phase='opening'|'playing'|'paused'|'ended'|'failed';
type Props={
 playback:VideoSession; id:number; target:VideoTarget; start:number; compact:boolean;
 onExpand:()=>void; onMinimize:()=>void; onSessionExpired:()=>void;
};
export default function VideoPlayer({playback,id,target,start,compact,onExpand,onMinimize,onSessionExpired}:Props){
 const element=useRef<HTMLVideoElement>(null);
 const stage=useRef<HTMLElement>(null);
 const transportButton=useRef<HTMLButtonElement>(null);
 const opener=useRef(document.activeElement instanceof HTMLElement?document.activeElement:null);
 const attempt=useRef<AbortController|undefined>(undefined);
 const objectUrl=useRef<string|undefined>(undefined);
 const offset=useRef(0);
 const timer=useRef<ReturnType<typeof setTimeout>|undefined>(undefined);
 const current=useRef(start);
 const ended=useRef(false);
 const [position,setPosition]=useState(current.current);
 const [duration,setDuration]=useState(target.kind==='dvd'?
  Math.min(target.preview?18:Infinity,target.chapters.reduce((total,chapter)=>total+chapter.seconds,0)):0);
 const [phase,setPhase]=useState<Phase>('opening');
 const [error,setError]=useState('');
 const [audio,setAudio]=useState(target.kind==='dvd'?target.audio:undefined);
 const [subtitle,setSubtitle]=useState(target.kind==='dvd'?target.subtitle:undefined);
 const [panel,setPanel]=useState<'chapters'|'tracks'|undefined>();
 const expired=useRef(onSessionExpired);
 expired.current=onSessionExpired;

 function update(value:number){current.current=value;setPosition(value);}
 function clearMedia(media=element.current){
  clearTimeout(timer.current);
  attempt.current?.abort();
  attempt.current=undefined;
  if(media){
   media.pause();
   media.removeAttribute('src');
   media.load();
  }
  if(objectUrl.current){URL.revokeObjectURL(objectUrl.current);objectUrl.current=undefined;}
 }
 const stop=useRef<()=>void>(()=>{});
 stop.current=()=>{
  clearMediaSession('video');
  releaseMediaFocus('video');
  playback.bookmark(target,ended.current?0:current.current);
  clearMedia();
 };
 const bind=React.useCallback((media:HTMLVideoElement|null)=>{
  if(!media&&element.current)stop.current();
  element.current=media;
 },[]);
 function fail(cause:unknown){
  clearMedia();
  setPhase('failed');
  setError(requestErrorMessage(cause));
  if(isApiRequestError(cause)&&cause.status===401)expired.current();
 }
 async function check(url:string,signal:AbortSignal){
  const response=await fetch(url,{method:'HEAD',signal,cache:'no-store',credentials:'same-origin',redirect:'error'});
  if(!response.ok)throw new ApiRequestError(response.status,'video_access',
   response.status===503?'This connection does not allow video playback.':'Video access changed. Reopen the source to continue.');
  return response;
 }
 const checkUrl=target.kind==='file'?target.url:target.base+'/access';
 async function open(at=current.current,selection={audio,subtitle}){
  const media=element.current;
  if(!media||playback.read()?.id!==id)return;
  claimMediaFocus('video');
  clearMedia(media);
  const controller=new AbortController();
  const signal=controller.signal;
  attempt.current=controller;
  ended.current=false;
  setError('');
  setPhase('opening');
  try{
   if(target.kind==='file'){
    const response=await check(target.url,signal);
    signal.throwIfAborted();
    if(!media.canPlayType(response.headers.get('content-type')||target.mediaType))
     throw new Error('This browser cannot play this video format.');
    offset.current=0;
    update(at);
    media.src=target.url;
    media.currentTime=at;
    await media.play();
   }else{
    if(typeof MediaSource==='undefined'||!MediaSource.isTypeSupported(dvdMediaType(false)))
     throw new Error('This browser cannot play streamed DVD video.');
    offset.current=dvdPosition(target,at).position;
    update(offset.current);
    await streamDvd(media,target,at,selection.audio,selection.subtitle,signal,url=>{
     // A cancelled attempt has already been cleared, so release its URL here.
     if(signal.aborted){URL.revokeObjectURL(url);signal.throwIfAborted();}
     objectUrl.current=url;
     void media.play().catch(cause=>{if(!signal.aborted)fail(cause);});
    });
   }
  }catch(cause){if(!signal.aborted)fail(cause);}
 }
 useEffect(()=>{void open();return()=>stop.current();},[id]);
 // While playing, recheck access so revoked access stops buffered video. A
 // network hiccup is not a revocation; the next check or request decides.
 const watching=phase==='playing'||phase==='opening';
 useEffect(()=>{
  if(!watching)return;
  const controller=new AbortController();
  let timer:ReturnType<typeof setTimeout>;
  async function validate(){
   try{await check(checkUrl,controller.signal);}
   catch(cause){
    if(controller.signal.aborted)return;
    if(isApiRequestError(cause)&&[401,403,404,503].includes(cause.status)){fail(cause);return;}
   }
   if(!controller.signal.aborted)timer=setTimeout(validate,5000);
  }
  timer=setTimeout(validate,5000);
  return()=>{controller.abort();clearTimeout(timer);};
 },[id,checkUrl,watching]);
 function pause(){
  clearTimeout(timer.current);
  timer.current=undefined;
  const media=element.current;
  if(target.kind==='dvd'||phase==='opening'){
   attempt.current?.abort();
   attempt.current=undefined;
  }
  media?.pause();
  setPhase('paused');
 }
 useMediaFocus('video',()=>{if(phase==='playing'||phase==='opening')pause();});
 function play(){
  const media=element.current;
  if(phase==='ended'){update(0);void open(0);}
  else if(target.kind==='file'&&phase==='paused'&&media?.currentSrc)void media.play().catch(fail);
  else void open();
 }
 function seek(value:number){
  if(!duration)return;
  const at=Math.min(Math.max(0,value),Math.max(0,duration-.08));
  update(at);
  if(target.kind==='file'&&element.current?.currentSrc){
   element.current.currentTime=at;
  }else if(phase==='playing'||phase==='opening'||timer.current){
   pause();
   timer.current=setTimeout(()=>{timer.current=undefined;void open(at);},180);
  }
 }
 function closeFromStage(){
  playback.close();
  requestAnimationFrame(()=>{
   if(opener.current?.getClientRects().length)opener.current.focus();
   else document.getElementById('workspace')?.focus({preventScroll:true});
  });
 }
 useEffect(()=>{
  if(!compact)transportButton.current?.focus({preventScroll:true});
 },[compact]);
 function onEnded(){
  if(!attempt.current||phase==='paused')return;
  ended.current=true;
  playback.bookmark(target,0);
  if(target.kind==='dvd'&&target.preview){closeFromStage();return;}
  setPhase('ended');
 }
 function selectTrack(kind:'audio'|'subtitle',value:string){
  const selected=value===''?undefined:Number(value);
  if(kind==='audio')setAudio(selected);else setSubtitle(selected);
  if(phase==='playing'||phase==='opening')void open(current.current,{audio:kind==='audio'?selected:audio,subtitle:kind==='subtitle'?selected:subtitle});
 }
 useMediaSession({
  owner:'video',identity:String(id),metadata:{title:target.title},element,enabled:phase!=='failed'&&phase!=='ended',
  play,pause,seek,stop:playback.close,
  position:()=>({position:current.current,duration}),
 });
 const running=phase==='playing'||phase==='opening';
 const chapterRows=target.kind==='dvd'&&target.chapters.map((chapter,index)=>({
  chapter, at:target.chapters.slice(0,index).reduce((sum,row)=>sum+row.seconds,0),
 }));
 return <section ref={stage} className={compact?'video-player video-mini':'video-player video-stage'} aria-label="Video player">
  {!compact&&<header>
   <button onClick={closeFromStage}>{target.kind==='dvd'?'Back to titles':'Close video'}</button>
   <h1>{target.title}</h1>
   <button onClick={()=>{onMinimize();transportButton.current?.focus();}}>Minimize</button>
  </header>}
  <div className="video-picture">
   <video ref={bind} playsInline preload="none" aria-label={target.title}
    onPlaying={event=>{if(attempt.current&&!event.currentTarget.paused)setPhase('playing');}}
    onLoadedMetadata={event=>{if(target.kind==='file'&&Number.isFinite(event.currentTarget.duration))setDuration(event.currentTarget.duration);}}
    onTimeUpdate={event=>{if(attempt.current)update(offset.current+event.currentTarget.currentTime);}}
    onEnded={onEnded}
    onError={()=>{if(attempt.current&&element.current?.error)fail(new Error('The video could not be decoded. Try another copy.'));}}/>
  </div>
  <div className="video-transport">
   {compact&&<strong>{target.title}</strong>}
   <button ref={transportButton} className="primary" type="button" onClick={running?pause:play}>{running?'Pause':phase==='failed'?'Retry':phase==='ended'?'Replay':'Play'}</button>
   {!compact&&<label className="seek"><span>{time(position)}</span><input aria-label="Seek video" type="range" min="0" max={duration||0} step=".1" value={Math.min(position,duration||0)} disabled={!duration||phase==='failed'} onChange={event=>seek(Number(event.target.value))}/><span>{time(duration)}</span></label>}
   {compact?<><button onClick={onExpand}>Expand</button><button onClick={closeFromStage}>Close</button></>:
    <>
     {chapterRows&&chapterRows.length>1&&!target.preview&&<button aria-expanded={panel==='chapters'} onClick={()=>setPanel(panel==='chapters'?undefined:'chapters')}>Chapters</button>}
     {target.kind==='dvd'&&(target.tracks.audio.length>1||target.tracks.subtitles.length>0)&&<button aria-expanded={panel==='tracks'} onClick={()=>setPanel(panel==='tracks'?undefined:'tracks')}>Audio &amp; subtitles</button>}
     {document.fullscreenEnabled&&<button onClick={()=>{
      const change=document.fullscreenElement?document.exitFullscreen():stage.current?.requestFullscreen();
      void change?.catch(()=>setError('Full screen is unavailable.'));
     }}>Full screen</button>}
    </>}
  </div>
  {phase==='opening'&&<p role="status">Opening video…</p>}
  {error&&<p className="notice error" role="alert">{error}</p>}
  {!compact&&panel==='chapters'&&chapterRows&&<div className="video-chapters">
   {chapterRows.map(({chapter,at})=><button key={chapter.number} onClick={()=>{seek(at);setPanel(undefined);}}>Chapter {chapter.number} <small>{time(at)}</small></button>)}
  </div>}
  {!compact&&panel==='tracks'&&target.kind==='dvd'&&<div className="video-options">
   {!!target.tracks.audio.length&&<label>Audio<select value={audio??target.tracks.audio[0].id} onChange={event=>selectTrack('audio',event.target.value)}>{target.tracks.audio.map((track,index)=><option key={track.id} value={track.id}>{trackLabel(track,index)}</option>)}</select></label>}
   {!!target.tracks.subtitles.length&&<label>Subtitles<select value={subtitle??''} onChange={event=>selectTrack('subtitle',event.target.value)}><option value="">Off</option>{target.tracks.subtitles.map((track,index)=><option key={track.id} value={track.id}>{trackLabel(track,index)}</option>)}</select></label>}
  </div>}
 </section>;
}
