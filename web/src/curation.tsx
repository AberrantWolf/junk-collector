import React,{useState} from '@collector/runtime';
import {FeedbackNotice,failure,type Feedback} from './details-form';
import type {components} from './generated/api';
import type {AnalysisTarget} from './entry-tab';
import {overviewSections} from './curation-overview';
import {identitySections} from './curation-identity';
import {copiesSections} from './curation-copies';
import {filesSections} from './curation-files';
import {attachmentsSections} from './curation-attachments';

// curation.js: the entry page's editing parts, served only where curation is
// allowed, so viewers never download them. Each tab's parts live in its own
// file (curation-overview.tsx to curation-attachments.tsx), owned by that
// tab's chunk; a tab adds a section or a named part there without editing
// this file. This file only mounts a section with its feedback line. Owned by
// chunk E6.
export * from './curation-overview';
export * from './curation-identity';
export * from './curation-copies';
export * from './curation-files';
export * from './curation-attachments';
export {RemoveEntryDialog} from './remove-entry';
export {CdSettings} from './library-settings';
export {CollectionsSettings} from './settings-collections-page';

type CollectionType=components['schemas']['ModuleDescriptor'];
type Item=components['schemas']['PresentedItem'];
const sections={...overviewSections,...identitySections,...copiesSections,...filesSections,...attachmentsSections};
export type Props={section:string;item:Item;collectionTypes:CollectionType[];analysis?:AnalysisTarget;onAnalysis?:(target:AnalysisTarget)=>void;onSaved:(item:Item)=>void;onSessionExpired:()=>void};

export default function EntryEditor({section,item,collectionTypes,analysis,onAnalysis,onSaved,onSessionExpired}:Props){
 const [feedback,setFeedback]=useState<Feedback>();const [busy,setBusy]=useState(false);
 const fail=(error:unknown)=>failure(error,onSessionExpired,setFeedback);
 function saved(next:Item,text?:string){onSaved(next);if(text)setFeedback({kind:'success',text});}
 const open=(name:string,detail?:unknown)=>window.dispatchEvent(new CustomEvent(name,{detail}));
 if(!item.content_permissions.can_edit)return <p className="notice" role="note">{item.content_permissions.message||'This entry cannot be edited.'}</p>;
 const Section=sections[section];
 return <div className="embedded-panel" aria-busy={busy}><FeedbackNotice feedback={feedback}/>
  {Section?<Section item={item} collectionTypes={collectionTypes} analysis={analysis} onAnalysis={onAnalysis} busy={busy} setBusy={setBusy} saved={saved} fail={fail} open={open} onSessionExpired={onSessionExpired}/>:<p role="alert" className="notice error">This part of the page is not available.</p>}
 </div>;
}
