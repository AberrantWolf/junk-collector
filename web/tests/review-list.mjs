import {fileURLToPath} from 'node:url';
import {build} from 'esbuild';
import assert from 'node:assert/strict';
const result=await build({entryPoints:[fileURLToPath(new URL('../src/review-list.ts',import.meta.url))],bundle:true,write:false,format:'esm'});
const {proposesGrouping,groupingAllowed,maxGroupedAlbums}=await import('data:text/javascript;base64,'+Buffer.from(result.outputFiles[0].text).toString('base64'));

// Reasons come from the server with their ways out; grouping is proposed by a
// reason that offers "group_album", whatever its code.
const reason=(code,...actions)=>({code,level:'decision',label:code,sentence:code+'.',ways_out:actions.map(action=>({action,label:action}))});
const grouping=reason('grouping_proposal','group_album','keep_separate');
const cover=reason('missing_artwork','add_cover','accept_as_is');
// The entry's own review reasons decide, whether or not a loaded list row exists.
assert.equal(proposesGrouping([grouping],undefined),true,'an entry opened from a link must still open grouping');
assert.equal(proposesGrouping([cover,grouping],[]),true,'a row from another page must not hide grouping');
assert.equal(proposesGrouping([],[grouping]),false,'a stale list row must not reopen a settled grouping');
assert.equal(proposesGrouping(undefined,[grouping]),true,'the list row stands in until the review loads');
assert.equal(proposesGrouping(undefined,undefined),false,'no information means no proposal');
assert.equal(proposesGrouping([cover],undefined),false,'other reasons never open grouping');

const music=(count,collection=()=> 'c1')=>Array.from({length:count},(_,index)=>({module:'org.junk.music',collection_id:collection(index)}));
assert.equal(groupingAllowed(music(1)),false,'one entry cannot be grouped');
assert.equal(groupingAllowed(music(2)),true);
assert.equal(groupingAllowed(music(maxGroupedAlbums)),true,'the server limit itself is allowed');
assert.equal(groupingAllowed(music(maxGroupedAlbums+1)),false,'the button must match the server limit');
assert.equal(groupingAllowed(music(2,index=>'c'+index)),false,'entries from different collections cannot be grouped');
assert.equal(groupingAllowed([...music(1),{module:'org.junk.games',collection_id:'c1'}]),false,'only music entries can be grouped');
console.log('Review list decisions match what grouping accepts.');
