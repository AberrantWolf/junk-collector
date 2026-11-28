import {mkdir,writeFile} from 'node:fs/promises';
import path from 'node:path';
import {fileURLToPath} from 'node:url';
import assert from 'node:assert/strict';
import {settingsSection,openActivity} from './shell.mjs';
import {expect,chooseFolder} from './support/browser.mjs';

export async function bulkLibraryJourney(page,{scratch,hasFlac,startProviderFixture}){
 const nav=page.getByRole('navigation',{name:'Places'});
 const folder=path.join(scratch,'Bulk library journey');
 for(const [name,sectors] of [['Disc 2 discovered first',226],['Disc 1 discovered later',225]]){
  await mkdir(path.join(folder,name,'tracks'),{recursive:true});
  await writeFile(path.join(folder,name,'disc.cue'),'FILE "tracks/disc.bin" BINARY\n TRACK 01 AUDIO\n INDEX 01 00:00:00\n');
  await writeFile(path.join(folder,name,'tracks/disc.bin'),Buffer.alloc(sectors*2352,1));
 }
 await writeFile(path.join(folder,'notes.txt'),'Keep this unassigned file visible in review.');
 startProviderFixture();
 await nav.getByRole('button',{name:'Add',exact:true}).click();
 const imports=page.getByRole('region',{name:'Imports workspace'});
 await chooseFolder(page,imports.getByLabel('Choose folders',{exact:true}),folder);
 await imports.getByRole('button',{name:'Start import',exact:true}).waitFor();
 assert.equal(await imports.getByLabel('Look up names and covers').isChecked(),true);
 assert.equal(await imports.getByLabel('Also save as').inputValue(),'default');
 assert.equal(await imports.locator('.check-folder').count(),2,'Nested tracks became separate or unassigned packages');
 // The unassigned file is listed for review, outside the two packages.
 const unassigned=imports.locator('details').filter({hasText:'notes.txt'});await expect(unassigned).toHaveCount(1);
 await unassigned.locator(':scope > summary').click();
 await imports.getByText(/Bulk library journey\/notes.txt/).waitFor();
 // Interrupt a real browser transfer, reload, then reselect the entire folder.
 let releaseUpload;const held=new Promise(resolve=>{releaseUpload=resolve;});
 await page.route('**/api/v1/imports/*/files/*',async route=>{await held;await route.abort('aborted').catch(()=>{});},{times:1});
 await imports.getByRole('button',{name:'Start import',exact:true}).click();
 await imports.getByRole('progressbar',{name:'Uploading files',exact:true}).waitFor();
 const intakeId=new URL(page.url()).searchParams.get('item');assert.ok(intakeId);
 releaseUpload();await page.reload({waitUntil:'domcontentloaded'});
 await expect.poll(async()=>{const count=await page.getByRole('region',{name:'Imports workspace'}).count();if(!count){const status=await page.evaluate(async()=>{const c=new AbortController();setTimeout(()=>c.abort(),2000);try{return (await fetch('/api/v1/me',{signal:c.signal})).status;}catch(e){return String(e);}});console.log('Bulk reload account status:',status);}return count;},{timeout:60000}).toBe(1);
 await chooseFolder(page,imports.getByLabel('Reselect folder to resume upload'),folder);
 await expect.poll(()=>page.evaluate(async id=>{const r=await fetch(`/api/v1/intakes/${id}`);if(!r.ok)return 0;return (await r.json()).preserved;},intakeId),{timeout:60000}).toBe(2);
 const members=await page.evaluate(async id=>(await(await fetch(`/api/v1/intakes/${id}/members?limit=32`)).json()).items,intakeId);
 const ids=members.map(m=>m.import.target_item_id);assert.equal(new Set(ids).size,2,'Conflicting release disc placements must remain available for reviewed grouping');
 await expect.poll(()=>page.evaluate(async ids=>Promise.all(ids.map(async id=>(await(await fetch(`/api/v1/items/${id}`)).json()).title)),ids),{timeout:60000}).toEqual(['Bulk resolved album','Bulk resolved album']);
 await expect.poll(()=>page.evaluate(async id=>(await(await fetch(`/api/v1/intakes/${id}`)).json()).state,intakeId),{timeout:60000}).toBe('completed');
 await nav.getByRole('button',{name:'Review',exact:true}).click();
 await page.getByRole('searchbox',{name:'Search collection'}).fill('Bulk resolved album');
 const metadata=page.getByRole('region',{name:'Review workspace'});
 await metadata.getByRole('button',{name:'All entries',exact:true}).click();
 await metadata.locator(`[data-item-id="${ids[0]}"]`).click();
 await metadata.getByRole('region',{name:'Review selected entry'}).getByRole('heading',{name:'Bulk resolved album',exact:true}).waitFor();
 await metadata.getByRole('button',{name:'Back to the list',exact:true}).click();
 await expect(metadata.locator(`[data-item-id="${ids[0]}"]`)).toBeFocused();
 await expect(metadata.getByRole('button',{name:'All entries',exact:true})).toHaveAttribute('aria-current','page');
 for(const id of ids){const row=metadata.locator(`[data-item-id="${id}"]`).locator('..');await row.getByRole('checkbox').check();}
 await metadata.getByRole('button',{name:'Group into one album',exact:true}).click();
 const grouping=page.getByRole('region',{name:'Review album grouping'});
 await grouping.getByLabel('Destination album',{exact:true}).selectOption(ids[1]);
 for(const field of ['Title','Artist / edition text','Identity link','Album information','Selected artwork'])await grouping.getByLabel(field,{exact:true}).selectOption(ids[1]);
 await grouping.getByRole('button',{name:'Review grouping',exact:true}).click();
 await grouping.getByRole('button',{name:'Confirm album grouping',exact:true}).waitFor();
 await page.screenshot({path:fileURLToPath(new URL('../test-results/bulk-metadata-grouping-desktop.png',import.meta.url)),fullPage:true});
 await page.setViewportSize({width:390,height:844});
 assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth),false,'Grouping review overflows on mobile');
 await page.screenshot({path:fileURLToPath(new URL('../test-results/bulk-metadata-grouping-mobile.png',import.meta.url)),fullPage:true});
 await grouping.getByRole('button',{name:'Confirm album grouping',exact:true}).focus();
 await page.keyboard.press('Enter');
 await page.getByRole('region',{name:'Album grouping history'}).getByRole('button',{name:'Undo album grouping'}).waitFor();
 const destinationId=new URL(page.url()).searchParams.get('item');assert.equal(destinationId,ids[1]);
 const merged=await page.evaluate(async ids=>Promise.all(ids.map(async id=>(await(await fetch(`/api/v1/items/${id}`)).json()))),ids);
 assert.equal(merged[0].merged_into,destinationId);assert.equal(merged[1].specimens.length,2);assert.equal(merged[1].captures.length,2);
 await page.setViewportSize({width:1440,height:1000});
 // The default mode plays the CD originals before preparation.
 await nav.getByRole('button',{name:'Library',exact:true}).click();
 await page.getByRole('searchbox',{name:'Search collection'}).fill('Bulk resolved album');
 await page.locator('.collection-row').filter({hasText:'Bulk resolved album'}).click();
 const unprepared=page.getByRole('region',{name:'Album tracks'});
 await unprepared.locator('.music-track').first().waitFor();
 const live=page.waitForResponse(response=>response.request().method()==='GET'
  &&response.url().includes('/music-stream/')&&response.url().includes('mode=high_bandwidth'));
 await page.locator('.detail-actions').getByRole('button',{name:'Play',exact:true}).click();
 assert.equal((await live).headers()['content-type'],'audio/flac');
 const livePlayer=page.getByRole('region',{name:'Music player'});
 await expect.poll(()=>livePlayer.locator('audio').evaluate(audio=>!audio.paused&&audio.currentTime>0)).toBe(true);
 if(hasFlac){
  // Extra formats are reached from Settings → Storage.
  const storage=await settingsSection(page,'Storage');await storage.getByRole('button',{name:'Open extra formats',exact:true}).click();
  await page.getByRole('region',{name:'Extra formats',exact:true}).getByRole('button',{name:'Add a format…',exact:true}).click();
  const preparation=page.getByRole('region',{name:'Prepare audio workspace'});
  const row=preparation.locator(`[data-item-id="${destinationId}"]`).locator('..');await row.getByRole('checkbox').check();
  await preparation.getByRole('button',{name:'Start FLAC preparation',exact:true}).click();
  const batch=page.getByRole('region',{name:'Review batch'});
  await batch.waitFor();
  await expect.poll(()=>new URL(page.url()).searchParams.get('batch')).toBeTruthy();
  const batchId=new URL(page.url()).searchParams.get('batch');
  const batchSummary=()=>page.evaluate(async id=>{const s=await(await fetch('/api/v1/bulk-library/'+id)).json();return {selected:s.selected,tracks:s.tracks,succeeded:s.succeeded,failed:s.failed,pending:s.pending};},batchId);
  await expect.poll(async()=>(await batchSummary()).tracks).toBe(2);assert.equal((await batchSummary()).selected,1);
  const listedBatches=page.waitForResponse(r=>new URL(r.url()).pathname==='/api/v1/bulk-library'&&r.request().method()==='GET');
  await openActivity(page);
  // Batch rows are listed first, in the server's order; open the row for this batch.
  const batchIndex=(await(await listedBatches).json()).items.findIndex(listed=>listed.id===batchId);assert.ok(batchIndex>=0);
  await page.getByRole('region',{name:'Activity workspace'}).locator('button.collection-row').nth(batchIndex).click();
  assert.equal(new URL(page.url()).searchParams.get('batch'),batchId);
  await batch.waitFor();
  await expect.poll(async()=>{const s=await batchSummary();return [s.succeeded,s.failed,s.pending];},{timeout:60000}).toEqual([1,0,0]);
  await batch.getByRole('button',{name:'Open album preparation'}).click();
  await expect(page.getByRole('region',{name:'Album preparation'}).getByRole('listitem',{name:'FLAC'})).toContainText(/(\d+) of \1 tracks?/);
  await nav.getByRole('button',{name:'Library',exact:true}).click();
  await page.locator('.collection-row').filter({hasText:'Bulk resolved album'}).click();
  const album=page.getByRole('region',{name:'Album tracks'});
  await page.locator('.detail-actions').getByRole('button',{name:'Play',exact:true}).click();
  await page.waitForFunction(()=>{const audio=document.querySelector('.music-player audio');if(audio){audio.loop=true;return !audio.paused&&audio.currentTime>.1;}return false;});
  const savedQueue=()=>page.evaluate(()=>{const key=Object.keys(localStorage).find(k=>k.startsWith('collector.music-queue.v1.'));return JSON.parse(localStorage.getItem(key));});
  const directQueue=await savedQueue();
  assert.equal(directQueue.tracks.length,2,'Album Play did not replace the earlier queue');
  const availability=await page.evaluate(async id=>(await(await fetch(`/api/v1/items/${id}/client-playback`)).json()).tracks,destinationId);
  assert.deepEqual(directQueue.tracks.map(track=>track.representationId),availability.map(track=>track.state.representation_id),'Album Play did not follow server disc order');
  const directPlayer=page.getByRole('region',{name:'Music player'});
  await directPlayer.getByRole('slider').fill('1');
  await expect.poll(()=>directPlayer.locator('audio').evaluate(audio=>audio.currentTime)).toBeGreaterThan(.9);
  await directPlayer.getByRole('button',{name:'Next track',exact:true}).click();
  await page.waitForFunction(expected=>{const audio=document.querySelector('.music-player audio');return audio&&!audio.paused&&audio.dataset.representationId===expected;},availability[1].state.representation_id);
  await directPlayer.getByRole('button',{name:'Pause',exact:true}).click();
  await directPlayer.locator('audio').evaluate(audio=>audio.loop=false);
  await album.locator('.music-track').last().getByRole('button',{name:/^Play track /}).click();
  await page.waitForFunction(()=>{const audio=document.querySelector('.music-player audio');if(audio){audio.loop=true;return !audio.paused&&audio.currentTime>.1;}return false;});
  await expect.poll(async()=>(await savedQueue()).tracks.length).toBe(1);
  await expect(directPlayer.getByRole('button',{name:'Next track',exact:true})).toBeDisabled();
  await directPlayer.getByRole('button',{name:'Pause',exact:true}).click();
  await directPlayer.locator('audio').evaluate(audio=>audio.loop=false);
  await album.locator('.music-disc').last().locator('header').getByRole('button',{name:/^Play /}).click();
  await page.waitForFunction(expected=>{const audio=document.querySelector('.music-player audio');if(audio){audio.loop=true;return !audio.paused&&audio.currentTime>.1&&audio.dataset.representationId===expected;}return false;},availability[1].state.representation_id);
  await expect.poll(async()=>(await savedQueue()).tracks.length).toBe(1);
  await directPlayer.getByRole('button',{name:'Pause',exact:true}).click();await directPlayer.locator('audio').evaluate(audio=>audio.loop=false);
  await page.locator('.detail-actions').getByRole('button',{name:'Add to queue',exact:true}).click();
  const player=page.getByRole('region',{name:'Music player'});if(!await player.locator('.queue-track').first().isVisible())await player.getByRole('button',{name:/Queue \(/}).click();
  await player.locator('.queue-track').filter({hasText:'Bulk resolved album'}).last().click();
  await player.locator('audio').evaluate(audio=>{audio.loop=true;});
  await page.waitForFunction(()=>{const audio=document.querySelector('.music-player audio');return audio&&!audio.paused&&audio.currentTime>0.1;});
  const playing=await player.locator('audio').getAttribute('data-representation-id');
  await nav.getByRole('button',{name:'Review',exact:true}).click();
  await expect(page.getByRole('region',{name:'Review workspace'}).getByRole('button',{name:'All entries',exact:true})).toHaveAttribute('aria-current','page');
  await page.waitForTimeout(300);assert.equal(await player.locator('audio').getAttribute('data-representation-id'),playing);
  assert.equal(await player.locator('audio').evaluate(a=>a.paused),false,'Workspace navigation stopped actual playback');
  await player.getByRole('button',{name:'Pause',exact:true}).click();
  await player.locator('audio').evaluate(audio=>{audio.loop=false;});
 }
 await nav.getByRole('button',{name:'Library',exact:true}).click();
 await page.getByRole('searchbox',{name:'Search collection'}).fill('pressing');
 console.log('Bulk library journey passed: interrupted folder upload, metadata, confirmed grouping, FLAC preparation, Activity, mobile/keyboard review and actual playback including direct album/track Play with queue replacement, numeric disc order, seek and next.');
 return {album:merged[1]};
}
