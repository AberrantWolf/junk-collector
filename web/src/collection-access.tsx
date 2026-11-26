import React,{useEffect,useState,api,useOperationScope,isApiRequestError,requestErrorMessage} from '@collector/runtime';
import type {components} from './generated/api';
import {saveGrant} from './grant-command';

type Collection=components['schemas']['PresentedCollection'];
type Grant=components['schemas']['GrantView'];
type GrantPage=components['schemas']['Page_GrantView'];
type Feedback={kind:'success'|'error';text:string};

// Who has access to one collection: Settings → This collection → People.
export default function CollectionAccess({collection,onSessionExpired}:{collection:Collection;onSessionExpired:()=>void}){
 const collectionId=collection.id;
 const [grants,setGrants]=useState<Grant[]>([]);const [loadedScope,setLoadedScope]=useState('');const [search,setSearch]=useState('');const [cursor,setCursor]=useState<string|null>(null);const [username,setUsername]=useState('');const [role,setRole]=useState<'viewer'|'curator'|'owner'>('viewer');const [feedback,setFeedback]=useState<Feedback>();const [busy,setBusy]=useState(false);const [loading,setLoading]=useState(false);
 const scope=JSON.stringify([collectionId,search]);const reads=useOperationScope(scope);const writes=useOperationScope(collectionId);
 const rowsCurrent=loadedScope===scope;
 
 function fail(error:unknown){if(isApiRequestError(error)&&error.code==='unauthenticated'){onSessionExpired();return;}setFeedback({kind:'error',text:requestErrorMessage(error,'Only a collection owner can change access.')});}
 const query=`/collections/${collectionId}/grants?limit=50&search=${encodeURIComponent(search)}`;
 function adopt(page:GrantPage){setGrants(page.items);setCursor(page.next_cursor??null);setLoadedScope(scope);}
 useEffect(()=>{
  if(!collectionId)return;setLoading(true);setFeedback(undefined);
  const timer=setTimeout(()=>void reads.run(attempt=>api<GrantPage>(query,{signal:attempt.signal}),{success:adopt,failure:fail,settled:()=>setLoading(false)}),150);
  return()=>{clearTimeout(timer);reads.cancel();};
 },[scope]);
 async function more(){if(!rowsCurrent||!cursor||loading)return;setLoading(true);await reads.run(attempt=>api<GrantPage>(`${query}&cursor=${encodeURIComponent(cursor)}`,{signal:attempt.signal}),{success:page=>{setGrants(previous=>[...previous,...page.items]);setCursor(page.next_cursor??null);},failure:fail,settled:()=>setLoading(false)});}
 async function save(){
  const exact=username.trim();if(!collectionId||!exact)return;setBusy(true);setFeedback(undefined);reads.cancel();
  await writes.run(async attempt=>{
   await saveGrant(attempt,collectionId,exact,role);
   return api<GrantPage>(query,{signal:attempt.signal});
  },{success:page=>{adopt(page);setUsername('');setFeedback({kind:'success',text:`Access for ${exact} saved.`});},failure:fail,settled:()=>{setBusy(false);setLoading(false);}});
 }
 async function remove(grant:Grant,origin:string){
  if(!collectionId||origin!==scope||!rowsCurrent)return;setBusy(true);setFeedback(undefined);reads.cancel();
  await writes.run(async attempt=>{
   await attempt.wait(api(`/collections/${collectionId}/grants/${encodeURIComponent(grant.username)}?expected_revision=${grant.revision}`,{method:'DELETE',signal:attempt.signal}));
   return api<GrantPage>(query,{signal:attempt.signal});
  },{success:page=>{adopt(page);setFeedback({kind:'success',text:`Access for ${grant.username} removed.`});},failure:fail,settled:()=>{setBusy(false);setLoading(false);}});
 }
 return <div className="embedded-panel"><section data-unsaved={!!username} aria-busy={busy}>{collection?.content_permissions.message&&<p className="notice" role="note">{collection.content_permissions.message}</p>}
 <label>Search people<input disabled={busy} type="search" value={search} onChange={event=>setSearch(event.target.value)} /></label><form onSubmit={event=>{event.preventDefault();void save();}}><div className="form-grid"><label>Username<input required disabled={busy} autoComplete="off" value={username} onChange={event=>setUsername(event.target.value)}/></label><label>Role<select disabled={busy} value={role} onChange={event=>setRole(event.target.value as typeof role)}><option value="viewer">Viewer</option><option value="curator">Curator</option><option value="owner">Owner</option></select></label></div><button disabled={busy||!username.trim()}>Add or update access</button></form>
 {feedback&&<p role={feedback.kind==='error'?'alert':'status'} className={`notice ${feedback.kind==='error'?'error':''}`}>{feedback.text}</p>}{loading&&<p role="status">Loading…</p>}{rowsCurrent&&grants.map(grant=><p className="stored-file" key={grant.user_id}><span>{grant.username} · {grant.role}</span><button disabled={busy} onClick={()=>void remove(grant,loadedScope)}>Remove</button></p>)}{rowsCurrent&&cursor&&<button disabled={loading||busy} onClick={()=>void more()}>Show more</button>}
 </section></div>;
}
