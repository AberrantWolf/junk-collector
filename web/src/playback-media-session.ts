import {useEffect,useRef,type RefObject} from 'react';

const actions:MediaSessionAction[]=['play','pause','stop','previoustrack','nexttrack','seekto','seekbackward','seekforward'];
let binding:symbol|undefined;

type Options={
 identity:string;
 metadata:MediaMetadataInit|undefined;
 element:RefObject<HTMLMediaElement|null>;
 enabled:boolean;
 play:()=>void;
 pause:()=>void;
 stop:()=>void;
 seek:(position:number)=>void;
 position:()=>{position:number;duration:number};
 previous?:()=>void;
 next?:()=>void;
};

export function usePlaybackMediaSession(options:Options){
 const clear=useRef<()=>void>(()=>{});
 const latest=useRef(options);
 latest.current=options;
 const {identity,metadata,element,enabled}=options;
 const hasPrevious=!!options.previous, hasNext=!!options.next;
 useEffect(()=>{
  const media=element.current;
  if(!enabled||!metadata||!media||!('mediaSession' in navigator))return;
  const session=navigator.mediaSession;
  const owner=Symbol();
  binding=owner;
  if(typeof MediaMetadata!=='undefined')session.metadata=new MediaMetadata(metadata);
  function synchronize(){
   if(binding!==owner||latest.current.element.current!==media||!latest.current.enabled)return;
   const {duration,position}=latest.current.position();
   session.playbackState=media!.paused?'paused':'playing';
   try{
    if(Number.isFinite(duration)&&duration>0&&media!.playbackRate>0)
     session.setPositionState({duration,playbackRate:media!.playbackRate,position:Math.max(0,Math.min(position,duration))});
    else session.setPositionState();
   }catch{/* Optional on older browsers. */}
  }
  function dispatch(action:()=>void){
   if(binding===owner&&latest.current.enabled)action();
  }
  const handlers:Partial<Record<MediaSessionAction,MediaSessionActionHandler>>={
   play:()=>dispatch(()=>latest.current.play()),pause:()=>dispatch(()=>latest.current.pause()),
   stop:()=>dispatch(()=>latest.current.stop()),
   previoustrack:hasPrevious?()=>dispatch(()=>latest.current.previous?.()):undefined,
   nexttrack:hasNext?()=>dispatch(()=>latest.current.next?.()):undefined,
   seekto:details=>dispatch(()=>{if(details.seekTime!==undefined)latest.current.seek(details.seekTime);}),
   seekbackward:details=>dispatch(()=>latest.current.seek(latest.current.position().position-(details.seekOffset??10))),
   seekforward:details=>dispatch(()=>latest.current.seek(latest.current.position().position+(details.seekOffset??10))),
  };
  for(const action of actions)try{session.setActionHandler(action,handlers[action]||null);}catch{/* Unsupported action. */}
  const events=['play','pause','loadedmetadata','durationchange','timeupdate','seeked','ratechange'];
  for(const event of events)media.addEventListener(event,synchronize);
  synchronize();
  const deactivate=()=>{
   for(const event of events)media.removeEventListener(event,synchronize);
   if(binding!==owner)return;
   binding=undefined;
   session.metadata=null;
   session.playbackState='none';
   try{session.setPositionState();}catch{/* Optional on older browsers. */}
   for(const action of actions)try{session.setActionHandler(action,null);}catch{/* Unsupported action. */}
  };
  clear.current=deactivate;
  return deactivate;
 },[enabled,identity,metadata?.title,metadata?.artist,metadata?.album,metadata?.artwork?.[0]?.src,hasPrevious,hasNext]);
 return ()=>clear.current();
}
