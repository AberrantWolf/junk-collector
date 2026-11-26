import React from './runtime';
import type {EntryTabProps} from './entry-tab';
import type {components} from './generated/api';
import DocumentAttachments from './document-attachments';

type Item=components['schemas']['PresentedItem'];

// The entry page's Attachments tab: a curator edits artwork and documents;
// a viewer sees what is shared. Owned by chunk E5.
export default function EntryAttachments({entry,canEdit,editor,onSessionExpired}:EntryTabProps){
 return (canEdit?<>{editor('artwork')}{editor('documents')}</>:<ViewerAttachments item={entry} onSessionExpired={onSessionExpired}/>);
}

function ViewerAttachments({item,onSessionExpired}:{item:Item;onSessionExpired:()=>void}){
 const photos=item.assets.filter(asset=>asset.kind!=='document'&&!asset.archived);
 const documents=item.assets.some(asset=>asset.kind==='document');
 return <><section aria-labelledby="entry-photos-heading" className="entry-photos"><h3 id="entry-photos-heading">Photos and scans</h3>{photos.length?<div>{photos.map(asset=><a key={asset.id} href={`/api/v1/collections/${item.collection_id}/assets/${asset.id}/original`} target="_blank" rel="noopener noreferrer"><img src={`/api/v1/collections/${item.collection_id}/assets/${asset.id}/thumbnail?revision=${asset.revision}`} alt={asset.alt_text||`${item.title} image`} loading="lazy"/></a>)}</div>:<p className="muted">No photos or scans are shared with you.</p>}</section>{documents?<DocumentAttachments item={item} onSessionExpired={onSessionExpired}/>:<section aria-labelledby="entry-documents-heading"><h3 id="entry-documents-heading">Documents</h3><p className="muted">No documents are shared with you.</p></section>}</>;
}
