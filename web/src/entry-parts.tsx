import React,{useEffect,useState,api,isApiRequestError,requestErrorMessage,collectionType} from './runtime';
import type {components} from './generated/api';
import {presentationLabel} from './presentation-labels';
import {addMusicTracks,audioMediaType} from './music-queue';

// Pieces an entry shows wherever it appears: the Library side pane and the
// entry page. They are type-neutral; type-specific parts come from the
// collection type registry.

type Item=components['schemas']['PresentedItem'];
type LibraryRow=components['schemas']['LibraryEntry'];

export function Artwork({item,large=false,retryable=false}:{item:Item|LibraryRow;large?:boolean;retryable?:boolean}){
 const updating='summary_state' in item&&item.summary_state!=='ready';
 const artwork='assets' in item?item.assets.find(asset=>asset.id===item.primary_artwork):item.artwork;const [failed,setFailed]=useState(false);const [attempt,setAttempt]=useState(0);
 useEffect(()=>{setFailed(false);setAttempt(0);},[artwork?.id,artwork?.revision]);
 return <div className="artwork-stack"><div className={`artwork ${large?'large':''}`}>{updating?<span role="img" aria-label="Artwork summary updating" className="art-placeholder"><b aria-hidden="true">…</b><small>Updating</small></span>:artwork?(failed?<span className="preview-failed"><small>Preview unavailable</small>{(large||retryable)&&<button aria-label="Retry artwork" onClick={()=>{setFailed(false);setAttempt(v=>v+1);}}>{large?'Retry artwork':'↻'}</button>}</span>:<img key={attempt} src={`/api/v1/collections/${item.collection_id}/assets/${artwork.id}/thumbnail?revision=${artwork.revision}&retry=${attempt}`} loading="lazy" alt={artwork.alt_text||`${item.title} artwork`} onError={()=>setFailed(true)}/>):<span role="img" aria-label="No artwork attached" className="art-placeholder"><b aria-hidden="true">◇</b><small>No art</small></span>}</div>{('metadata_tentative' in item?item.metadata_tentative:item.effective_metadata.resolution==='tentative')&&<small className="metadata-state">Suggested metadata</small>}</div>;
}

export function ImportProgress(){
 return <span className="album-import-status"><svg aria-hidden="true" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/></svg><strong>Import in progress</strong></span>;
}

// The actions an entry offers in its "⋯" menu, the same in the Library pane
// and on the entry page. Empty for a viewer, so callers show no menu then.
export type EntryMenuHandlers={onAddToList:()=>void;onReview:()=>void;onExtraFormats:()=>void;onActivity:()=>void;onManageAccess:()=>void;onRestore:()=>void;onRemove:()=>void;onOpenEntry:(item:string)=>void};
export function entryMenuItems(item:Item,curation:boolean,handlers:EntryMenuHandlers):React.ReactNode[]{
 const type=collectionType(item.domain.module);const noun=type.nouns.entry.one;
 const canEdit=curation&&item.content_permissions.can_edit;
 const items:React.ReactNode[]=[];
 if(curation&&item.effective_permissions.can_curate&&!item.deleted&&type.lists.whole==='items')items.push(<button key="list" onClick={handlers.onAddToList}>Add to list</button>);
 if(canEdit&&!item.deleted)items.push(<button key="review" onClick={handlers.onReview}>Open in Review</button>);
 if(canEdit&&!item.deleted&&item.supports_listening)items.push(<button key="formats" onClick={handlers.onExtraFormats}>Extra formats</button>);
 if(canEdit)items.push(<button key="activity" onClick={handlers.onActivity}>Activity for this {noun}</button>);
 if(curation&&item.effective_permissions.can_manage_access)items.push(<button key="access" onClick={handlers.onManageAccess}>Collection access</button>);
 if(canEdit){
  if(item.deleted&&item.merged_into)items.push(<button key="merged" onClick={()=>handlers.onOpenEntry(item.merged_into!)}>Open the {noun} it was merged into</button>);
  else if(item.deleted)items.push(<button key="restore" onClick={handlers.onRestore}>Restore</button>,<button key="delete" onClick={handlers.onRemove}>Delete permanently…</button>);
  else items.push(<button key="remove" onClick={handlers.onRemove}>Remove or delete…</button>);
 }
 return items;
}

// What the module says about the entry, plus accepted purchases.
export function EntryFacts({item,heading}:{item:Item;heading:string}){
 const presentation=item.presentation;
 return <>{presentation&&<section aria-label="Additional details"><h3>{heading}</h3>{presentation.available&&presentation.fields.map(field=><p key={field.label}><strong>{field.label}:</strong> {field.value}</p>)}{presentation.badges.map(badge=><span className={`identity ${badge.tone}`} key={badge.label}>{badge.label}</span>)}{presentation.limitations.map(value=><p className="muted" key={value}>{value}</p>)}{!presentation.available&&<details><summary>Technical details</summary>{presentation.fields.map(field=><p key={field.label}>{field.label}: {field.value}</p>)}</details>}{!presentation.available&&presentation.values.map(value=><details key={value.label}><summary>Technical details: {value.label}</summary><pre>{JSON.stringify(value.value,null,2)}</pre></details>)}</section>}{item.purchase_orders?.length?<section aria-label="Accepted purchases"><h3>Purchases &amp; preorders</h3>{item.purchase_orders.map(order=><p key={order.id}><strong>{order.title}</strong>: {order.status.replaceAll('_',' ')} · {order.retailer} · {order.platform} {order.edition}{order.intentional_duplicate?' · Intentional duplicate':''}</p>)}</section>:null}</>;
}

// Recorded checks and every stored file, each downloadable.
export function EntryStoredFiles({item,refresh,onSessionExpired}:{item:Item;refresh:number;onSessionExpired:()=>void}){
 const [evidence,setEvidence]=useState<{id:string;kind:string;outcome:string}[]>([]);const [error,setError]=useState('');const [loading,setLoading]=useState(true);const [retry,setRetry]=useState(0);const [queueNotice,setQueueNotice]=useState('');
 useEffect(()=>{const controller=new AbortController();setEvidence([]);setError('');setLoading(true);api<typeof evidence>(`/items/${item.id}/evidence`,{signal:controller.signal}).then(value=>{if(!controller.signal.aborted)setEvidence(value);}).catch(e=>{if(controller.signal.aborted)return;if(isApiRequestError(e)&&e.code==='unauthenticated')onSessionExpired();else setError(requestErrorMessage(e));}).finally(()=>{if(!controller.signal.aborted)setLoading(false);});return()=>controller.abort();},[item.id,item.revision,refresh,retry]);
 return <><dl><dt>Physical copies</dt><dd>{item.specimens.length}</dd><dt>Imports</dt><dd>{item.captures.length}</dd><dt>Identification</dt><dd>{presentationLabel(item.identity)}</dd></dl><h3>Checks</h3>{loading?<p role="status">Loading checks…</p>:error?<div role="alert" className="error">Checks could not be loaded. {error}<button onClick={()=>setRetry(v=>v+1)}>Retry checks</button></div>:!evidence.length?<p className="muted">No checks recorded.</p>:evidence.map(e=><p className="evidence" key={e.id}><span>{presentationLabel(e.kind,'Check')}</span><strong>{e.outcome}</strong></p>)}<h3>Stored files</h3>{queueNotice&&<p role="status">{queueNotice}</p>}{item.captures.flatMap(c=>c.representations).flatMap(r=>r.files.map((f,i)=>{const url=`/api/v1/items/${item.id}/representations/${r.id}/${f.index}`;return <div className="stored-file" key={`${r.id}/${f.index}`}>{item.deleted?<span>{f.name}</span>:<a href={url} download={f.name}>{f.name}</a>}<small>{(f.bytes/1048576).toFixed(1)} MiB · {r.role==='preservation_master'?'Original':r.role==='lossless_derivative'?'Lossless extra format':'Lossy extra format'}</small>{!item.deleted&&r.role==='preservation_master'&&audioMediaType(f.name)&&<button onClick={()=>{const count=addMusicTracks([{itemId:item.id,collectionId:item.collection_id,album:item.title,title:f.name,position:i+1,representationId:r.id,fileIndex:f.index,mediaType:audioMediaType(f.name)!,artwork:item.primary_artwork||undefined,original:true}]);setQueueNotice(count?'Added file to your queue.':'Your queue is full. Remove tracks to add more.');}}>Add file to queue</button>}</div>;}))}</>;
}
