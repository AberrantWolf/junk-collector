import type React from 'react';
import type {components} from './generated/api';
import type {AnalysisTarget} from './entry-tab';

// What an editing part of curation.js receives from the entry page (see
// curation.tsx). Owned by chunk E6; the tab chunks only read it.
type Item=components['schemas']['PresentedItem'];
type CollectionType=components['schemas']['ModuleDescriptor'];
export type CuratorPartProps={
 item:Item;collectionTypes:CollectionType[];
 analysis?:AnalysisTarget;onAnalysis?:(target:AnalysisTarget)=>void;
 busy:boolean;setBusy:(busy:boolean)=>void;
 // Reports a saved entry, with an optional sentence to show.
 saved:(item:Item,text?:string)=>void;
 fail:(error:unknown)=>void;
 // Asks the shell to open another page (the older window-event route).
 open:(name:string,detail?:unknown)=>void;
 onSessionExpired:()=>void;
};
// The editing sections one tab adds, by the name the tab asks for.
export type CuratorSections=Record<string,React.ComponentType<CuratorPartProps>>;
