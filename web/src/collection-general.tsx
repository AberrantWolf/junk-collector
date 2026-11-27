import React,{useRef,useState,api,isApiRequestError,requestErrorMessage} from '@collector/runtime';
import type {components} from './generated/api';

// Settings → This collection → General: renaming the collection, for its
// Owners. Ships in collection-access.js. Owned by chunk S2.

type Collection=components['schemas']['PresentedCollection'];

export function RenameCollection({collection,onChanged,onSessionExpired}:{collection:Collection;onChanged:()=>void;onSessionExpired:()=>void}){
 const [draft,setDraft]=useState(collection.name);const [busy,setBusy]=useState(false);const [error,setError]=useState('');const [notice,setNotice]=useState('');
 // One key per exact request, so sending the same rename again after a lost
 // answer gets the first answer instead of a conflict.
 const request=useRef<{body:string;key:string}|undefined>(undefined);
 const changed=draft.trim()!==collection.name;
 async function save(){
  if(!changed||!draft.trim())return;
  const body=JSON.stringify({expected_revision:collection.revision,name:draft.trim()});
  if(request.current?.body!==body)request.current={body,key:crypto.randomUUID()};
  setBusy(true);setError('');setNotice('');
  try{
   const renamed=await api<{name:string}>(`/collections/${collection.id}/name`,{method:'PUT',headers:{'Idempotency-Key':request.current.key},body,operation:'Rename collection'});
   setDraft(renamed.name);setNotice(`Renamed to “${renamed.name}”.`);request.current=undefined;onChanged();
  }catch(failure){
   if(isApiRequestError(failure)&&failure.code==='unauthenticated'){onSessionExpired();return;}
   if(isApiRequestError(failure)&&failure.code==='revision_conflict'){setError('Someone else changed this collection while you were renaming it. Check the name and save again.');onChanged();}
   else setError(requestErrorMessage(failure,'Only an Owner of this collection can rename it.'));
  }finally{setBusy(false);}
 }
 return <form className="settings-collection-rename" data-unsaved={changed} aria-busy={busy} onSubmit={event=>{event.preventDefault();void save();}}>
  <label>Name<input value={draft} maxLength={256} disabled={busy} autoComplete="off" onChange={event=>{setDraft(event.target.value);setNotice('');}}/></label>
  {error&&<p role="alert" className="notice error">{error}</p>}
  {notice&&<p role="status">{notice}</p>}
  <div className="button-row"><button className="primary" disabled={busy||!changed||!draft.trim()}>{busy?'Saving…':'Save name'}</button>{changed&&<button type="button" disabled={busy} onClick={()=>{setDraft(collection.name);setError('');}}>Undo</button>}</div>
 </form>;
}
