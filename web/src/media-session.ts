import {useEffect,useRef,type RefObject} from 'react';
import {useMediaFocusOwner} from './media-dock';

// The browser has one set of media keys and one lock-screen card. Only the
// player that holds media focus installs them, and a player clears them only
// while they are still its own.
const actions:MediaSessionAction[]=['play','pause','stop','previoustrack','nexttrack','seekto','seekbackward','seekforward'];
let bound:string|undefined;

export function clearMediaSession(owner:string){
 if(bound!==owner||!('mediaSession' in navigator))return;
 bound=undefined;
 const session=navigator.mediaSession;
 session.metadata=null;
 session.playbackState='none';
 try{session.setPositionState?.();}catch{/* Optional on older browsers. */}
 for(const action of actions)try{session.setActionHandler(action,null);}catch{/* Unsupported action. */}
}

type Options={
 owner:string;
 /** Changes whenever the metadata changes; the card is rebuilt then. */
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

export function useMediaSession(options:Options){
 const latest=useRef(options);latest.current=options;
 const focus=useMediaFocusOwner();
 const {owner,identity,metadata,element,enabled}=options;
 // Before any player has asked for focus, whoever is playing may bind.
 const active=enabled&&!!metadata&&(focus===undefined||focus===owner);
 const hasPrevious=!!options.previous,hasNext=!!options.next;
 useEffect(()=>{
  const media=element.current;
  if(!active||!media||!('mediaSession' in navigator)){clearMediaSession(owner);return;}
  const session=navigator.mediaSession;
  bound=owner;
  if(typeof MediaMetadata!=='undefined')session.metadata=new MediaMetadata(latest.current.metadata);
  function synchronize(){
   if(bound!==owner||latest.current.element.current!==media)return;
   const {duration,position}=latest.current.position();
   session.playbackState=media!.paused?'paused':'playing';
   try{
    if(Number.isFinite(duration)&&duration>0&&media!.playbackRate>0)
     session.setPositionState?.({duration,playbackRate:media!.playbackRate,position:Math.max(0,Math.min(position,duration))});
    else session.setPositionState?.();
   }catch{/* Optional on older browsers. */}
  }
  const handlers:Partial<Record<MediaSessionAction,MediaSessionActionHandler>>={
   play:()=>latest.current.play(),pause:()=>latest.current.pause(),stop:()=>latest.current.stop(),
   previoustrack:hasPrevious?()=>latest.current.previous?.():undefined,
   nexttrack:hasNext?()=>latest.current.next?.():undefined,
   seekto:details=>{if(details.seekTime!==undefined)latest.current.seek(details.seekTime);},
   seekbackward:details=>latest.current.seek(latest.current.position().position-(details.seekOffset??10)),
   seekforward:details=>latest.current.seek(latest.current.position().position+(details.seekOffset??10)),
  };
  for(const action of actions)try{session.setActionHandler(action,handlers[action]||null);}catch{/* Unsupported action. */}
  const events=['play','pause','loadedmetadata','durationchange','timeupdate','seeked','ratechange'];
  for(const event of events)media.addEventListener(event,synchronize);
  synchronize();
  return()=>{for(const event of events)media.removeEventListener(event,synchronize);clearMediaSession(owner);};
 },[active,owner,identity,hasPrevious,hasNext]);
}
