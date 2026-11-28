import React,{useEffect,useState,api,isApiRequestError,requestErrorMessage,addMusicTracks,audioMediaType} from './runtime';
import type {components} from './generated/api';
import {presentationLabel} from './presentation-labels';
import {bytes} from './work-progress';

// The Files tab for someone who can't edit the entry: a viewer, anyone on the
// browsing address (where curation.js is never served), or a curator looking
// at a removed entry. It lists what is stored, read-only: each import's
// original files and the other files saved from them (extra formats), each a
// download, and the checks recorded for the entry with their outcomes.
//
// The server decides what a reader may see: it leaves files a viewer may not
// download out of the entry it sends, so every file listed here is one the
// download address serves to this reader. A removed entry lists its files by
// name only, since they can't be downloaded until it is restored. Nothing
// here reads a file's bytes.

type Item=components['schemas']['PresentedItem'];
type Capture=components['schemas']['PresentedCapture'];
type Representation=components['schemas']['PresentedRepresentation'];
type Evidence=components['schemas']['PresentedEvidence'];

const dateText=(value:string)=>new Date(value).toLocaleDateString(undefined,{dateStyle:'medium'});
function formatName(representation:Representation){
 const kind=representation.role==='lossless_derivative'?'Lossless extra format':'Extra format';
 const profile=representation.profile;
 return `${kind} · ${representation.format.toUpperCase()}${profile&&'bitrate_kbps' in profile&&profile.bitrate_kbps?` ${profile.bitrate_kbps} kbps`:''}`;
}

export default function EntryStoredFiles({item,onSessionExpired}:{item:Item;onSessionExpired:()=>void}){
 const [notice,setNotice]=useState('');
 const imports=item.captures.filter(capture=>capture.representations.some(value=>value.files.length>0));
 function queue(representation:Representation,file:Representation['files'][number]){
  const added=addMusicTracks([{itemId:item.id,collectionId:item.collection_id,album:item.title,title:file.name,position:file.index+1,representationId:representation.id,fileIndex:file.index,mediaType:audioMediaType(file.name)!,artwork:item.primary_artwork||undefined,original:true}]);
  setNotice(added?`Added “${file.name}” to your queue.`:'Your queue is full (5,000 tracks). Remove tracks to add more.');
 }
 function fileList(representation:Representation,original:boolean){
  return representation.files.map(file=><li key={`${representation.id}/${file.index}`}>
   {item.deleted?<span>{file.name}</span>:<a href={`/api/v1/items/${item.id}/representations/${representation.id}/${file.index}`} download={file.name}>{file.name}</a>}
   <small>{bytes(file.bytes)}</small>
   {original&&!item.deleted&&audioMediaType(file.name)&&<button type="button" aria-label={`Add file to queue: ${file.name}`} onClick={()=>queue(representation,file)}>Add file to queue</button>}
  </li>);
 }
 return <>
  <section aria-labelledby="entry-stored-files"><h3 id="entry-stored-files">Saved files</h3>
   {notice&&<p role="status">{notice}</p>}
   {!imports.length?<p className="muted">{item.captures.length?'No files you can download are saved for this entry.':'No files are saved for this entry.'}</p>
   :imports.map((capture,index)=><StoredImport key={capture.id} capture={capture} title={imports.length>1?`Import ${index+1} · ${dateText(capture.created_at)}`:`Imported ${dateText(capture.created_at)}`} fileList={fileList}/>)}
  </section>
  <RecordedChecks item={item} onSessionExpired={onSessionExpired}/>
 </>;
}

function StoredImport({capture,title,fileList}:{capture:Capture;title:string;fileList:(representation:Representation,original:boolean)=>React.ReactNode}){
 const originals=capture.representations.filter(value=>value.role==='preservation_master'&&value.files.length>0);
 const others=capture.representations.filter(value=>value.role!=='preservation_master'&&value.files.length>0);
 return <article className="entry-import" aria-label={title}>
  <h4>{title}</h4>
  {originals.length>0&&<div className="entry-import-files"><p className="muted">Original files</p><ul>{originals.map(value=>fileList(value,true))}</ul></div>}
  {others.map(value=><div className="entry-import-files" key={value.id}><p className="muted">{formatName(value)}</p><ul>{fileList(value,false)}</ul></div>)}
 </article>;
}

// The checks recorded for the entry, each with its outcome, so a reader
// sees what was checked without anything claiming more than that.
function RecordedChecks({item,onSessionExpired}:{item:Item;onSessionExpired:()=>void}){
 const [evidence,setEvidence]=useState<Evidence[]>();const [error,setError]=useState('');const [retry,setRetry]=useState(0);
 useEffect(()=>{const controller=new AbortController();setError('');setEvidence(undefined);api<Evidence[]>(`/items/${item.id}/evidence`,{signal:controller.signal}).then(value=>{if(!controller.signal.aborted)setEvidence(value);}).catch(e=>{if(controller.signal.aborted)return;if(isApiRequestError(e)&&e.code==='unauthenticated')onSessionExpired();else setError(requestErrorMessage(e));});return()=>controller.abort();},[item.id,item.revision,retry]);
 return <section aria-labelledby="entry-recorded-checks"><h3 id="entry-recorded-checks">Recorded checks on this entry</h3>
  {error?<div role="alert" className="error">Checks could not be loaded. {error} <button type="button" onClick={()=>setRetry(v=>v+1)}>Retry checks</button></div>
  :!evidence?<p role="status">Loading checks…</p>
  :!evidence.length?<p className="muted">No checks recorded.</p>
  :<ul className="stored-check-list">{evidence.map(e=><li className="evidence" key={e.id}><span>{presentationLabel(e.kind,'Check')}</span> <strong>{presentationLabel(e.outcome,e.outcome[0].toUpperCase()+e.outcome.slice(1))}</strong></li>)}</ul>}
 </section>;
}
