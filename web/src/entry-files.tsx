import React,{useState} from './runtime';
import type {EntryTabProps} from './entry-tab';

// The entry page's Files tab: what is stored for the entry. Each import with
// its files and actions, then the type's part (extra formats for music and
// game soundtracks), import history, and Expert checks, closed at the
// bottom. Curators only; the editing parts load from curation.js. Owned by
// chunk E4.
export default function EntryFiles({type,partProps,editor}:EntryTabProps){
 const {FilesExtras}=type.components;
 // Expert checks load only once opened, so the tab reads nothing it doesn't
 // show.
 const [expert,setExpert]=useState(false);
 return <>
  <section aria-labelledby="entry-imports"><h3 id="entry-imports">Imports</h3>{editor('imports')}</section>
  {FilesExtras&&<FilesExtras {...partProps}/>}
  <section aria-labelledby="entry-import-history"><h3 id="entry-import-history">Import history</h3>{editor('history')}</section>
  <details className="entry-expert" open={expert} onToggle={event=>setExpert(event.currentTarget.open)}><summary>Expert checks</summary>{expert&&editor('expert')}</details>
 </>;
}
