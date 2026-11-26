import React,{collectionTypeOf,typeLabel,type CollectionSettingsProps} from './runtime';
import type {components} from './generated/api';
import LazyManagement from './lazy-management';
import {link,ActivityLink,type Section,type SectionContext} from './settings-sections';

// Settings → This collection: the collection chosen in the sidebar, plus
// the sections its type adds (type-settings-parts.tsx). Owned by chunk S2.

type Collection=components['schemas']['PresentedCollection'];

function General({collection}:SectionContext){return <dl className="settings-facts"><dt>Name</dt><dd>{collection!.name}</dd><dt>Type</dt><dd>{typeLabel(collection!)}</dd></dl>;}
function People({collection,onSessionExpired}:SectionContext){return <LazyManagement key={collection!.id} name="collection-access" props={{collection,onSessionExpired}}/>;}
function EmailReceipts({userId,collection,canAdminister,onSessionExpired,onChanged}:SectionContext){return <LazyManagement key={collection!.id} name="purchase-inbox" props={{userId,collection:collection!.id,canCurate:true,canCreate:collectionTypeOf(collection).purchasesCreateEntries,canAdminister,onSessionExpired,onChanged}}/>;}
const ExtraFormatsLink=link('preparation','Open extra formats','Extra FLAC or Opus copies saved beside the originals.');
const RemovedLink=link('library-removed','Show removed entries','Removed entries keep their files until you delete them.');
function Storage({collection,onPage}:SectionContext){return <>{collection!.supports_listening&&<ExtraFormatsLink onPage={onPage}/>}<RemovedLink onPage={onPage}/></>;}
// A section a collection type adds, given the collection.
function typeSection(Component:React.ComponentType<CollectionSettingsProps>){return ({collection,onChanged,onSessionExpired}:SectionContext)=><Component key={collection!.id} collection={collection!} onChanged={onChanged} onSessionExpired={onSessionExpired}/>;}

// The sections of one collection, before checking the person's role. With
// no collection chosen, the built-in ones are still listed so an address
// naming one can ask which collection is meant.
export function collectionSections(collection?:Collection):Section[]{
 const type=collection?collectionTypeOf(collection):undefined;
 return [
  {id:'general',label:'General',requires:'curate',Component:General},
  {id:'people',label:'People',requires:'manage',Component:People},
  ...(type?.components.settings||[]).map(value=>({id:`${type!.key}/${value.id}`,label:value.label,requires:value.requires,Component:typeSection(value.Component)})),
  {id:'email',label:'Email receipts',requires:'curate',Component:EmailReceipts},
  {id:'storage',label:'Storage',requires:'curate',Component:Storage},
  {id:'activity',label:'Activity',requires:'curate',Component:ActivityLink},
 ];
}
