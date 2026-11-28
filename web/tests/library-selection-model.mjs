import {fileURLToPath} from 'node:url';
import {build} from 'esbuild';
import assert from 'node:assert/strict';
const result=await build({entryPoints:[fileURLToPath(new URL('../src/library-selection-model.ts',import.meta.url))],bundle:true,write:false,format:'esm'});
const {tickable,selectedRows,prune,toggle,tickAll,selectionActions,maxSelected,maxGrouped,counted}=await import('data:text/javascript;base64,'+Buffer.from(result.outputFiles[0].text).toString('base64'));

const row=(id,extra={})=>({id,collection_id:'c1',module:'albums',title:id,can_edit:true,deleted:false,...extra});
const types={albums:{albumGroups:true,noun:{one:'album',many:'albums'}},games:{albumGroups:false,noun:{one:'game',many:'games'}}};
const typeOf=module=>types[module]??{albumGroups:false,noun:{one:'entry',many:'entries'}};

// Who gets ticks: every action changes the collection.
assert.equal(tickable(row('a'),true),true);
assert.equal(tickable(row('a'),false),false,'the browsing listener offers no ticks');
assert.equal(tickable(row('a',{can_edit:false}),true),false,'a viewer gets no ticks');
assert.equal(tickable(row('a',{deleted:true}),true),false,'a removed entry cannot be ticked');

// The ticked rows follow the list's order, not the order they were ticked.
const rows=[row('a'),row('b'),row('c')];
assert.deepEqual(selectedRows(rows,new Set(['c','a']),true).map(r=>r.id),['a','c']);
assert.deepEqual(selectedRows(rows,new Set(['a']),false),[],'losing curation drops the selection');

// Rows that leave the list lose their tick; an unchanged set stays the same object.
const ids=new Set(['a','b']);
assert.equal(prune(ids,rows,true),ids);
assert.deepEqual([...prune(ids,[row('a'),row('c')],true)],['a']);
assert.deepEqual([...prune(ids,[row('a'),row('b',{deleted:true})],true)],['a'],'a row removed elsewhere loses its tick');

// Ticking and unticking; the limit refuses more.
assert.deepEqual([...toggle(new Set(),'a',true)],['a']);
assert.deepEqual([...toggle(new Set(['a']),'a',false)],[]);
const full=new Set(Array.from({length:maxSelected},(_,i)=>'x'+i));
assert.equal(toggle(full,'y',true),full,'past the limit nothing is added');
assert.equal(toggle(full,'x1',false).size,maxSelected-1,'unticking still works at the limit');

// Select all shown adds only tickable rows, keeps earlier ticks, stops at the limit.
assert.deepEqual([...tickAll(new Set(['z']),[row('a'),row('b',{can_edit:false}),row('c',{deleted:true})],true)].sort(),['a','z']);
const many=Array.from({length:maxSelected+5},(_,i)=>row('r'+i));
assert.equal(tickAll(new Set(),many,true).size,maxSelected);

// What the ticked set allows.
let actions=selectionActions([row('a'),row('b')],typeOf);
assert.equal(actions.oneCollection,true);assert.equal(actions.groupOffered,true);assert.equal(actions.groupReason,'');
assert.deepEqual(actions.noun,{one:'album',many:'albums'});
actions=selectionActions([row('a')],typeOf);
assert.equal(actions.groupOffered,true);assert.notEqual(actions.groupReason,'','one album cannot be grouped');
actions=selectionActions([row('a'),row('b',{collection_id:'c2'})],typeOf);
assert.equal(actions.oneCollection,false,'lists and grouping work within one collection');assert.notEqual(actions.groupReason,'');
actions=selectionActions(Array.from({length:maxGrouped+1},(_,i)=>row('g'+i)),typeOf);
assert.notEqual(actions.groupReason,'','more than the grouping limit is refused');
actions=selectionActions(Array.from({length:maxGrouped},(_,i)=>row('g'+i)),typeOf);
assert.equal(actions.groupReason,'','exactly the limit can be grouped');
actions=selectionActions([row('a',{module:'games'}),row('b',{module:'games'})],typeOf);
assert.equal(actions.groupOffered,false,'a type without album groups is not offered grouping');
assert.deepEqual(actions.noun,{one:'game',many:'games'});
actions=selectionActions([row('a'),row('b',{module:'games'})],typeOf);
assert.equal(actions.groupOffered,false,'a mix including such a type is not offered grouping');
assert.deepEqual(actions.noun,{one:'entry',many:'entries'},'mixed types use the plain noun');
actions=selectionActions([row('a',{module:'unknown'}),row('b',{module:'unknown'})],typeOf);
assert.equal(actions.groupOffered,false,'an unknown type falls back to no grouping');
assert.equal(selectionActions([],typeOf).groupOffered,false);

assert.equal(counted(1,{one:'album',many:'albums'}),'1 album');
assert.equal(counted(3,{one:'album',many:'albums'}),'3 albums');
console.log('library selection model: ok');
