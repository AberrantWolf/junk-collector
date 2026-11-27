// Model tests for Settings → This collection → People: what changing your
// own access warns about, when the list may be read again afterwards, and
// when you are the only Owner.
import {fileURLToPath} from 'node:url';
import {build} from 'esbuild';
import assert from 'node:assert/strict';
const source=fileURLToPath(new URL('../src/',import.meta.url));
const result=await build({stdin:{contents:`export * from './people-changes';`,resolveDir:source,loader:'ts'},bundle:true,write:false,format:'esm',platform:'neutral'});
const {ownAccessLoss,stillManages,onlyOwner}=await import('data:text/javascript;base64,'+Buffer.from(result.outputFiles[0].text).toString('base64'));

// Stepping down or leaving always asks; keeping or raising your role does not.
for(const [current,next] of [['owner','curator'],['owner','viewer'],['curator','viewer'],['owner',null],['curator',null],['viewer',null]])assert.ok(ownAccessLoss(current,next),`${current} → ${next} asks first`);
for(const [current,next] of [['owner','owner'],['curator','curator'],['curator','owner'],['viewer','curator']])assert.equal(ownAccessLoss(current,next),undefined,`${current} → ${next} loses nothing`);
// What is lost differs: an Owner becoming Curator keeps editing entries.
assert.notEqual(ownAccessLoss('owner','curator'),ownAccessLoss('owner','viewer'));
assert.notEqual(ownAccessLoss('owner','curator'),ownAccessLoss('curator','viewer'));

// Only an Owner may read the list again after changing their own access.
assert.equal(stillManages('owner'),true);
for(const next of ['curator','viewer',null])assert.equal(stillManages(next),false);

// The only Owner is known only when every row is loaded.
const rows=[{user_id:'me',role:'owner'},{user_id:'alex',role:'curator'}];
assert.equal(onlyOwner(rows,'me',true),true);
assert.equal(onlyOwner(rows,'me',false),false,'a partial list cannot tell');
assert.equal(onlyOwner(rows,'alex',true),false);
assert.equal(onlyOwner([...rows,{user_id:'sam',role:'owner'}],'me',true),false);
assert.equal(onlyOwner(rows,undefined,true),false);
console.log('People role changes warn before you lose access and stop reading what you can no longer read.');
