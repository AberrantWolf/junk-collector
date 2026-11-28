import {fileURLToPath} from 'node:url';
import {build} from 'esbuild';
import assert from 'node:assert/strict';
const result=await build({entryPoints:[fileURLToPath(new URL('../src/review-list.ts',import.meta.url))],bundle:true,write:false,format:'esm'});
const {proposesGrouping,groupingAllowed,maxGroupedAlbums,reviewTab,filtersHideImports,tabCount,offeredReasons,splitReason,niceToHaveOnly}=await import('data:text/javascript;base64,'+Buffer.from(result.outputFiles[0].text).toString('base64'));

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

// The registry decides which types combine entries; here only music does.
const combines=module=>module==='org.junk.music';
const music=(count,collection=()=> 'c1')=>Array.from({length:count},(_,index)=>({module:'org.junk.music',collection_id:collection(index)}));
assert.equal(groupingAllowed(music(1),combines),false,'one entry cannot be grouped');
assert.equal(groupingAllowed(music(2),combines),true);
assert.equal(groupingAllowed(music(maxGroupedAlbums),combines),true,'the server limit itself is allowed');
assert.equal(groupingAllowed(music(maxGroupedAlbums+1),combines),false,'the button must match the server limit');
assert.equal(groupingAllowed(music(2,index=>'c'+index),combines),false,'entries from different collections cannot be grouped');
assert.equal(groupingAllowed([...music(1),{module:'org.junk.games',collection_id:'c1'}],combines),false,'only types that combine entries can be grouped');

// Three lists; the nice-to-haves switch rides on the tab, and old links open Needs you.
for(const tab of ['needs','polish','progress','added'])assert.equal(reviewTab(tab),tab);
for(const old of ['all','','nonsense'])assert.equal(reviewTab(old),'needs',`"${old}" opens Needs you`);
// Each tab's number is the rows its list shows.
const counts={needs_you:3,needs_you_with_polish:8,nice_to_haves:5,working:2,done_recently:4,needs_you_entries:2,needs_you_imports:1,setup:0,setup_systems:[]};
assert.equal(tabCount('needs','needs',counts),3);
assert.equal(tabCount('needs','polish',counts),8,'with nice-to-haves shown, Needs you counts them');
assert.equal(tabCount('progress','polish',counts),2);
assert.equal(tabCount('added','needs',counts),4);
// Only a catalog wait, which is about entries, hides imports that never
// became entries; search and reason narrow them on the server instead.
assert.equal(filtersHideImports({system:''}),false);
assert.equal(filtersHideImports({system:'gb'}),true);

// The reason filter: one type offers bare codes; several types name the type
// in each value, so a code they share stays one type's filter.
const option=(code,level='decision')=>({code,level,label:code});
const musicType={module:'org.junk.music',label:'Music',reasons:[option('no_match'),option('missing_artwork','polish'),option('import_failed','blocked')]};
const gamesType={module:'org.junk.games',label:'Video games',reasons:[option('no_match'),option('no_catalog','setup')]};
const values=groups=>groups.flatMap(group=>group.options.map(o=>o.value));
assert.deepEqual(values(offeredReasons([musicType],false)),['no_match','import_failed'],'nice-to-haves only while shown');
assert.deepEqual(values(offeredReasons([musicType],true)),['no_match','missing_artwork','import_failed']);
const both=values(offeredReasons([musicType,gamesType],false));
assert.deepEqual(both,['org.junk.music:no_match','org.junk.music:import_failed','org.junk.games:no_match'],'setup reasons have their own notice');
assert.equal(new Set(both).size,both.length,'each option is one choice, so the select cannot jump to another type');
assert.deepEqual(splitReason('org.junk.games:no_match'),{module:'org.junk.games',code:'no_match'});
assert.deepEqual(splitReason('no_match'),{module:'',code:'no_match'});
assert.deepEqual(splitReason(''),{module:'',code:''});
// Nice-to-have rows are those whose every reason is a nice-to-have.
assert.equal(niceToHaveOnly([option('missing_artwork','polish')]),true);
assert.equal(niceToHaveOnly([option('missing_artwork','polish'),option('no_match')]),false);
assert.equal(niceToHaveOnly([]),false,'a row still updating is not marked');
console.log('Review list decisions match what grouping accepts and what the lists show.');
