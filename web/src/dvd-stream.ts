import type {DvdTarget} from './video-session';
import {ApiRequestError} from './runtime';

export function dvdQuery(revision:number,title:number,first:number,last:number,angle:number){
 return new URLSearchParams({revision:String(revision),title:String(title),first:String(first),last:String(last),angle:String(angle)});
}

export function dvdPosition(target:DvdTarget,position:number){
 let start=0;
 const last=target.chapters.at(-1)!;
 for(const chapter of target.chapters){
  const end=start+chapter.seconds;
  if(position<end||chapter===last){
   const offset=Math.min(Math.max(0,position-start),Math.max(0,chapter.seconds-0.08));
   return {chapter:chapter.number,offset,position:start+offset};
  }
  start=end;
 }
 throw new Error('Choose a DVD chapter.');
}

function waitForEvent(target:EventTarget,event:string,signal:AbortSignal,timeout=15000){
 return new Promise<void>((resolve,reject)=>{
  if(signal.aborted){reject(signal.reason);return;}
  const cleanup=()=>{
   clearTimeout(timer);
   signal.removeEventListener('abort',abort);
   target.removeEventListener('error',fail);
   target.removeEventListener(event,done);
  };
  const done=()=>{cleanup();resolve();};
  const fail=()=>{cleanup();reject(new Error('The browser could not decode this DVD stream.'));};
  const abort=()=>{cleanup();reject(signal.reason);};
  const timer=setTimeout(fail,timeout);
  target.addEventListener(event,done,{once:true});
  target.addEventListener('error',fail,{once:true});
  signal.addEventListener('abort',abort,{once:true});
 });
}

export function dvdMediaType(audio:boolean){
 return 'video/mp4; codecs="avc1.42C01E'+(audio?', mp4a.40.2':'')+'"';
}

export async function streamDvd(
 element:HTMLVideoElement,target:DvdTarget,position:number,audio:number|undefined,subtitle:number|undefined,
 signal:AbortSignal,attached:(url:string)=>void,
){
 const point=dvdPosition(target,position);
 const query=dvdQuery(target.revision,target.number,point.chapter,target.chapters.at(-1)!.number,target.angle);
 if(audio!==undefined)query.set('audio',String(audio));
 if(subtitle!==undefined)query.set('subtitle',String(subtitle));
 if(point.offset>0)query.set('offset_ms',String(Math.floor(point.offset*1000)));
 if(target.preview){
  const duration=Math.min(18,target.chapters.reduce((total,chapter)=>total+chapter.seconds,0));
  query.set('preview_ms',String(Math.max(1,Math.floor((duration-point.position)*1000))));
 }
 const response=await fetch(target.base+'/stream?'+query,{signal,credentials:'same-origin',redirect:'error',cache:'no-store'});
 if(!response.ok||!response.body){
  const body=await response.json().catch(()=>undefined) as {error?:{code?:string;message?:string}}|undefined;
  throw new ApiRequestError(response.status,body?.error?.code||'video_error',
   body?.error?.message||'The DVD could not be opened.');
 }
 const mime=dvdMediaType(response.headers.get('x-collector-video-audio')==='yes');
 if(!MediaSource.isTypeSupported(mime))throw new Error('This browser cannot play the DVD video format.');
 const media=new MediaSource();
 const sourceOpen=waitForEvent(media,'sourceopen',signal);
 const url=URL.createObjectURL(media);
 element.src=url;
 attached(url);
 await sourceOpen;
 signal.throwIfAborted();
 const buffer=media.addSourceBuffer(mime);
 const reader=response.body.getReader();
 const wake=new EventTarget();
 const onTime=()=>wake.dispatchEvent(new Event('time'));
 element.addEventListener('timeupdate',onTime);
 try{
  while(true){
   signal.throwIfAborted();
   const end=buffer.buffered.length?buffer.buffered.end(buffer.buffered.length-1):0;
   if(end-element.currentTime>14){
    await waitForEvent(wake,'time',signal,25000);
    continue;
   }
   if(buffer.buffered.length&&element.currentTime-buffer.buffered.start(0)>25){
    buffer.remove(0,element.currentTime-8);
    await waitForEvent(buffer,'updateend',signal);
   }
   const chunk=await reader.read();
   signal.throwIfAborted();
   if(chunk.done)break;
   buffer.appendBuffer(chunk.value);
   await waitForEvent(buffer,'updateend',signal);
  }
  if(media.readyState==='open')media.endOfStream();
 }finally{
  element.removeEventListener('timeupdate',onTime);
  void reader.cancel().catch(()=>{});
 }
}
