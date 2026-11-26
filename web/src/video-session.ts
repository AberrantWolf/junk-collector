import {useSyncExternalStore} from 'react';

import type {components} from './generated/api';

export type DvdTrack=components['schemas']['DvdStreamTrack'];
export type DvdTracks=components['schemas']['DvdStreamTracks'];
type Chapter=components['schemas']['DvdChapter'];
type VideoBase = {capture:string; collection:string; title:string; base:string};
export type FileTarget = VideoBase & {kind:'file'; url:string; mediaType:string};
export type DvdTarget = VideoBase & {
 kind:'dvd'; revision:number; number:number; angle:number; chapters:Chapter[];
 tracks:DvdTracks; audio?:number; subtitle?:number; preview:boolean;
};
export type VideoTarget = FileTarget | DvdTarget;
type VideoRequest = {id:number; target:VideoTarget; start:number};

// The one video open in this tab, and where recently watched sources stopped.
// Pausing music when a video starts goes through the media dock's focus.
export class VideoSession {
 private current?:VideoRequest;
 private sequence=0;
 private listeners=new Set<()=>void>();
 private checkpoints=new Map<string,number>();
 private positionVersion=0;
 private positionListeners=new Set<()=>void>();

 read=()=>this.current;
 subscribe=(listener:()=>void)=>{
  this.listeners.add(listener);
  return ()=>this.listeners.delete(listener);
 };
 private publish(video?:VideoRequest){
  this.current=video;
  for(const listener of this.listeners)listener();
 }
 watch(target:VideoTarget,resume=false){
  this.publish({id:++this.sequence,target,start:resume?this.position(target):0});
 }
 close=()=>{if(this.current)this.publish();};

 private key(target:VideoTarget){
  return target.kind==='file' ? target.url :
   [target.base,target.revision,target.number,target.angle,target.chapters[0]?.number,target.chapters.at(-1)?.number].join('/');
 }
 bookmark(target:VideoTarget,position:number){
  if(target.kind==='dvd'&&target.preview)return;
  const key=this.key(target);
  this.checkpoints.delete(key);
  if(position>=1)this.checkpoints.set(key,position);
  if(this.checkpoints.size>50)this.checkpoints.delete(this.checkpoints.keys().next().value!);
  this.positionVersion++;
  for(const listener of this.positionListeners)listener();
 }
 readPositions=()=>this.positionVersion;
 subscribePositions=(listener:()=>void)=>{
  this.positionListeners.add(listener);
  return ()=>this.positionListeners.delete(listener);
 };
 position(target:VideoTarget){return this.checkpoints.get(this.key(target))||0;}
}
export function useVideoRequest(session:VideoSession){
 return useSyncExternalStore(session.subscribe,session.read);
}
// Re-renders when a saved position changes, such as when a video closes.
export function useVideoPositions(session:VideoSession){
 return useSyncExternalStore(session.subscribePositions,session.readPositions);
}

// Whether a collection holds Video archives. Video is not in the collection
// type registry yet, so shell files ask here instead of naming the type id.
export const VIDEO_MODULE='org.junk.video';
export function isVideoCollection(collection:{binding:components['schemas']['PresentedCollection']['binding']}|undefined){
 return collection?.binding.state==='assigned'&&collection.binding.module===VIDEO_MODULE;
}
// Parts outside the router (an entry's Watch buttons) ask it to open a video
// archive with this window event.
export type OpenVideoDetail={capture:string;collection:string};
export const OPEN_VIDEO_EVENT='collector-open-video';
