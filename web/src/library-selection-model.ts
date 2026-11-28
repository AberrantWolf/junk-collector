// The rules behind ticking Library rows (library-selection.tsx): which rows
// can be ticked, what the ticked set allows, and what is kept when the list
// changes. Kept free of React and the type registry so they can be tested
// alone; the caller passes what each row's type offers.

// The most entries one action takes. The server's list change refuses more
// (MAX_APPENDED_ENTRIES in collection_lists.rs).
export const maxSelected=200;
// The server combines at most this many entries into one album at a time
// (the same limit Review uses).
export const maxGrouped=32;

export type SelectableRow={id:string;collection_id:string;module:string;title:string;can_edit:boolean;deleted:boolean};
export type TypeFacts={albumGroups:boolean;noun:{one:string;many:string}};

// Every action here changes the collection (lists, grouping, removing), so
// a row can be ticked only where curation is allowed (not on the browsing
// listener), by someone who may edit it, and while it isn't removed.
export function tickable(row:Pick<SelectableRow,'can_edit'|'deleted'>,curation:boolean):boolean{
 return curation&&row.can_edit&&!row.deleted;
}

// The ticked rows, in the order the list shows them. Ticked rows that have
// left the list (removed elsewhere, say) or can no longer be ticked are
// dropped.
export function selectedRows<T extends SelectableRow>(rows:readonly T[],ids:ReadonlySet<string>,curation:boolean):T[]{
 return rows.filter(row=>ids.has(row.id)&&tickable(row,curation));
}

// Drops ticks for rows no longer in the list. Returns the same set when
// nothing changed, so React does not re-render.
export function prune(ids:ReadonlySet<string>,rows:readonly SelectableRow[],curation:boolean):ReadonlySet<string>{
 const keep=new Set(rows.filter(row=>ids.has(row.id)&&tickable(row,curation)).map(row=>row.id));
 return keep.size===ids.size?ids:keep;
}

// Ticks one row on or off. Ticking past the limit is refused (returns the
// same set).
export function toggle(ids:ReadonlySet<string>,id:string,on:boolean):ReadonlySet<string>{
 if(on===ids.has(id))return ids;
 if(on&&ids.size>=maxSelected)return ids;
 const next=new Set(ids);if(on)next.add(id);else next.delete(id);return next;
}

// Ticks every tickable row shown, up to the limit, keeping existing ticks.
export function tickAll(ids:ReadonlySet<string>,rows:readonly SelectableRow[],curation:boolean):ReadonlySet<string>{
 const next=new Set(ids);
 for(const row of rows){if(next.size>=maxSelected)break;if(tickable(row,curation))next.add(row.id);}
 return next;
}

export type SelectionActions={
 count:number;
 // The word for what is ticked: the type's own when every row shares one.
 noun:{one:string;many:string};
 // Lists and grouping work within one collection.
 oneCollection:boolean;
 // Group as one album is offered only when every ticked row's type
 // combines entries; `groupReason` says why it can't be used right now.
 groupOffered:boolean;
 groupReason:string;
};

export function selectionActions(rows:readonly SelectableRow[],typeOf:(module:string)=>TypeFacts):SelectionActions{
 const count=rows.length;
 const types=[...new Set(rows.map(row=>row.module))].map(typeOf);
 const shared=types.length===1?types[0]:undefined;
 const noun=shared?.noun??{one:'entry',many:'entries'};
 const oneCollection=new Set(rows.map(row=>row.collection_id)).size===1;
 const groupOffered=count>0&&types.every(type=>type.albumGroups);
 const groupReason=!groupOffered?'':!oneCollection?`Tick ${noun.many} from one collection to group them.`:count<2?`Tick at least two ${noun.many} to group them.`:count>maxGrouped?`Group up to ${maxGrouped} ${noun.many} at a time.`:'';
 return {count,noun,oneCollection,groupOffered,groupReason};
}

// "3 albums", "1 album".
export function counted(count:number,noun:{one:string;many:string}){return `${count} ${count===1?noun.one:noun.many}`;}
