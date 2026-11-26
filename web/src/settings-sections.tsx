import React,{type SettingsRequirement} from './runtime';
import type {components} from './generated/api';
import LazyManagement from './lazy-management';

// What every Settings section shares: its shape, the role it needs and the
// context it receives. The sections themselves live in one file per group:
// settings-you.tsx, settings-collection.tsx, settings-server.tsx (with
// Collections in settings-collections.tsx). settings-page.tsx lays them out.
//
// Each section says which role it needs, matching what its server routes
// require, so a person is never offered a form the server would refuse.
// Section ids are the address: /settings/<id>. Sections a collection type
// adds live under /settings/<type key>/<id>, so a type cannot shadow these.

type Collection=components['schemas']['PresentedCollection'];
type CollectionType=components['schemas']['ModuleDescriptor'];
type Account=components['schemas']['AccountView'];
export type SettingsLink='preparation'|'activity'|'library-removed';

// What every section receives.
export type SectionContext={
 userId:string;collection?:Collection;collections:Collection[];collectionTypes:CollectionType[];canAdminister:boolean;
 onPage:(page:SettingsLink)=>void;onCollectionCreated:(collection:Collection)=>void;onChanged:()=>void;
 onRecoveryCodesIssued:()=>void;onProfile:(account:Account)=>void;onSessionExpired:()=>void;
};
// `requires` absent means anyone signed in. Collection sections need the
// collection chosen; `collection` is then set.
export type Section={id:string;label:string;requires?:SettingsRequirement;Component:React.ComponentType<SectionContext>};
export type Group={id:'you'|'collection'|'server';label:string;sections:Section[]};

// A section that mounts one page of administration.js.
export function administration(page:string){
 return ({collections,collectionTypes,onSessionExpired,onCollectionCreated}:SectionContext)=><LazyManagement name="administration" props={{page,collections,collectionTypes,onSessionExpired,onCreated:onCollectionCreated}}/>;
}
// A section that is a sentence and a button to another page.
export function link(page:SettingsLink,label:string,text:string){return ({onPage}:{onPage:(page:SettingsLink)=>void})=><p>{text} <button type="button" onClick={()=>onPage(page)}>{label}</button></p>;}
export const ActivityLink=link('activity','Open Activity','Imports and background work, with their history.');

// Whether this person may use a section, by the role it needs.
export function allowed(section:Section,{curation,canAdminister,collection}:{curation:boolean;canAdminister:boolean;collection?:Collection}):boolean{
 if(!section.requires)return true;
 if(section.requires==='administer')return canAdminister;
 const permissions=collection?.effective_permissions;
 if(!curation||!permissions)return false;
 return section.requires==='manage'?permissions.can_manage_access:permissions.can_curate;
}
