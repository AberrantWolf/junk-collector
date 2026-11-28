import React,{useEffect,useRef,useState,api,isApiRequestError,requestErrorMessage,startMusicTracks,addMusicTracks,registerTypeComponents,registerFallbackComponents,type EntryPartProps} from './runtime';
import type {components} from './generated/api';
import MusicTracks,{albumQueueTracks,requestTrackEditing} from './music-tracks';
import {headerPlayback} from './album-playback';

// Entry-page parts each collection type supplies for the header, the facts
// line and the Overview tab (see collection-types.ts). An album that can't
// play as a whole is said once, as a Review reason in the problem strip.
// The Files tab's parts are in type-files-parts.tsx. Owned by chunk E1.
// Only app.js loads this file; curator-only parts load from curation.js.

type Item=components['schemas']['PresentedItem'];

// ---- Music ----

// Play and Add to queue for the whole album (or a game's soundtrack). They
// appear only when there are tracks that can play. Both take the server's
// album selection, so they agree with each other and never interleave discs.
// An album that cannot play as a whole is refused with the server's own
// sentence and the way out that fits the problem: disc numbers and versions
// (including which release disc each CD is) are chosen in "Edit tracks",
// anything else on the Files tab.
type PlaybackWords={play:string;queue:string};
const editTrackIssues=new Set<string>(['discs_unnumbered','duplicate_disc_numbers','alternative_imports','cd_discs_unplaced']);
function AlbumPlayback({item,canEdit,onOpenFiles,onSessionExpired,words={play:'Play',queue:'Add to queue'}}:EntryPartProps&{words?:PlaybackWords}){
 const [tracks,setTracks]=useState<number>();const [busy,setBusy]=useState(false);const [message,setMessage]=useState<{error:boolean;text:string;fix?:'files'|'tracks'}>();const request=useRef<AbortController|null>(null);
 useEffect(()=>()=>request.current?.abort(),[]);
 useEffect(()=>{if(item.deleted||!item.supports_listening){setTracks(0);return;}const controller=new AbortController();let timer:ReturnType<typeof setTimeout>;
  async function load(){try{const summary=await api<components['schemas']['TrackSummary']>(`/items/${item.id}/client-tracks/summary`,{signal:controller.signal});if(controller.signal.aborted)return;if(summary.pending){timer=setTimeout(()=>void load(),1500);return;}setTracks(summary.total_items??0);}catch(e){if(controller.signal.aborted)return;if(isApiRequestError(e)&&e.code==='unauthenticated')onSessionExpired();else setTracks(0);}}
  void load();return()=>{controller.abort();clearTimeout(timer);};
 },[item.id,item.revision,item.deleted,item.supports_listening]);
 const playback=headerPlayback(item,tracks);
 if(!playback.show)return null;
 async function run(kind:'play'|'queue'){
  request.current?.abort();const controller=new AbortController();request.current=controller;setMessage(undefined);
  if(playback.refusal){const issue=item.album_playback?.status==='needs_attention'?item.album_playback.issue:undefined;setMessage({error:true,text:playback.refusal,fix:!canEdit?undefined:issue&&editTrackIssues.has(issue)?'tracks':'files'});return;}
  setBusy(true);
  try{
   const queued=await albumQueueTracks(item,controller.signal);
   if(!queued.length){setMessage({error:false,text:'Nothing here can be played yet.'});return;}
   if(kind==='play'){if(!startMusicTracks(queued))throw new Error('The queue holds up to 5,000 tracks. Play a smaller selection.');if(!controller.signal.aborted)setMessage({error:false,text:`Playing ${queued.length===1?'one track':queued.length+' tracks'}.`});}
   else{const added=addMusicTracks(queued);if(!controller.signal.aborted)setMessage({error:false,text:added===queued.length?`Added ${added} ${added===1?'track':'tracks'} to your queue.`:`Added ${added} tracks. The queue is full (5,000 tracks).`});}
  }catch(e){if(controller.signal.aborted)return;if(isApiRequestError(e)&&e.code==='unauthenticated')onSessionExpired();else setMessage({error:true,text:requestErrorMessage(e)});}
  finally{if(request.current===controller){request.current=null;setBusy(false);}}
 }
 return <><button className="primary" disabled={busy} title="Replaces your queue" onClick={()=>void run('play')}>{words.play}</button><button disabled={busy} onClick={()=>void run('queue')}>{words.queue}</button>{message&&<p role={message.error?'alert':'status'} className={message.error?'entry-playback-message error':'entry-playback-message'}>{message.text}{message.fix==='files'&&<> <button type="button" onClick={onOpenFiles}>Open Files</button></>}{message.fix==='tracks'&&<> <button type="button" onClick={()=>{if(requestTrackEditing(item.id))setMessage(undefined);else setMessage({...message,text:`${message.text} Fix it with Edit tracks on the Overview tab.`,fix:undefined});}}>Edit tracks</button></>}</p>}</>;
}

// The track list. The header offers Play for the whole entry, so the list
// offers only single tracks and discs. Curators get its "Edit tracks" switch.
function Tracks({item,canEdit,onAddToList,onOpenFiles,onChanged,onSessionExpired}:EntryPartProps){
 return <MusicTracks key={item.id} item={item} albumPlayback={false} canEditTracks={canEdit} onPrepared={onChanged} onAddToList={onAddToList} onOpenFiles={onOpenFiles} onSessionExpired={onSessionExpired}/>;
}


registerTypeComponents('org.junk.music',{
 facts:item=>[item.subtitle].filter(Boolean),
 HeaderActions:AlbumPlayback,
 Overview:Tracks,
});

// ---- Games ----

// The system, and whether a game catalog identified the files. The
// system is confirmed when it was typed or comes from a complete catalog
// match (the `platform` field); otherwise the files' header or extension
// may suggest one, which is said to be detected, not confirmed.
function gameSystem(item:Item):string|undefined{
 const confirmed=item.effective_metadata.domain_fields?.platform?.value;
 if(confirmed)return confirmed;
 return item.detected_system?`${item.detected_system} (detected from the files)`:undefined;
}
function gameIdentity(item:Item){
 const provider=item.effective_metadata.candidate?.provider;
 const check=provider==='org.junk.providers.local-dat'?'Identified by a game catalog':item.effective_metadata.title.source.source==='manual'?'Named by hand':item.captures.length?'Not identified by a game catalog yet':'No game files attached';
 return {system:gameSystem(item)||'System not identified',check};
}
// Overview says what the game is and whether its files check out, then its
// soundtrack when it has one. Copies and their parts belong on the Copies
// tab, not here.
function GameOverview(props:EntryPartProps){
 const {item}=props;const {system,check}=gameIdentity(item);
 return <><section aria-label="Game"><dl className="entry-summary"><dt>System</dt><dd>{system}</dd><dt>Files</dt><dd>{check}</dd></dl></section>{item.supports_listening&&<Tracks {...props}/>}</>;
}
// A game's header plays its soundtrack, in the same place an album's does.
const soundtrackWords={play:'Play soundtrack',queue:'Add soundtrack to queue'};

// The header reads like an album's: the title, then one line of what it
// is (the edition and the system), then Play when it has a soundtrack.
// Whether a catalog identified the files is on the Overview tab.
registerTypeComponents('org.junk.games',{
 facts:item=>[item.subtitle,gameSystem(item)].filter((value):value is string=>!!value),
 HeaderActions:props=><AlbumPlayback {...props} words={soundtrackWords}/>,
 Overview:GameOverview,
});

// ---- Types the registry does not know ----

// Any entry whose files play gets the track list, with Play in the header.
registerFallbackComponents({
 HeaderActions:AlbumPlayback,
 Overview:props=>props.item.supports_listening?<Tracks {...props}/>:null,
});
