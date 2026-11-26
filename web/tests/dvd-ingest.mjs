import {chromium,expect} from './support/browser.mjs';
import {fixturePort,spawn,spawnSync,stopProcess,waitForServer,serverBinary} from './support/runtime.mjs';
import {mkdtemp,mkdir,writeFile,readFile,cp,stat,symlink} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';
import {randomBytes} from 'node:crypto';

const playback=process.env.COLLECTOR_TEST_DVD_PLAYBACK==='1';
const scratch=await mkdtemp(path.join(tmpdir(),'collector-dvd-'));
function command(program,args,env={}){
 const result=spawnSync(program,args,{encoding:'utf8',timeout:60000,env:{...process.env,...env}});
 assert.equal(result.status,0,program+' failed: '+result.stderr);
}
const disc=path.join(scratch,'authored');
const movie=path.join(scratch,'title.mpg');
function makeChapter(file,color,frequency){
 command('ffmpeg',['-hide_banner','-loglevel','error','-f','lavfi','-i',`color=c=${color}:s=720x480:r=30000/1001`,
  '-f','lavfi','-i',`sine=frequency=${frequency}:sample_rate=48000`,'-f','lavfi','-i','sine=frequency=1760:sample_rate=48000',
  '-t','2','-map','0:v','-map','1:a','-map','2:a','-target','ntsc-dvd','-aspect','4:3','-y',file]);
}
const second=path.join(scratch,'chapter-2.mpg');
makeChapter(movie,'blue',440);
makeChapter(second,'green',880);
let secondInput=second;
if(playback){
 const cue=path.join(scratch,'cue.png');
 command('ffmpeg',['-v','error','-f','lavfi','-i','color=black:s=96x32','-vf','drawbox=x=10:y=8:w=70:h=16:color=white:t=fill,format=rgb24','-frames:v','1','-update','1','-y',cue]);
 const markup=path.join(scratch,'cue.xml');
 await writeFile(markup,`<subpictures format="NTSC"><stream><spu start="00:00:00.25" end="00:00:01.50" image="${cue}" transparent="000000" xoffset="312" yoffset="224"/></stream></subpictures>`);
 const mux=spawnSync('spumux',[markup],{input:await readFile(second),timeout:60000});
 assert.equal(mux.status,0,mux.stderr?.toString());
 secondInput=path.join(scratch,'chapter-2-with-cue.mpg');
 await writeFile(secondInput,mux.stdout);
}
const author=path.join(scratch,'author.xml');
await writeFile(author,`<dvdauthor dest="${disc}" format="ntsc"><vmgm/><titleset><titles><audio lang="en"/><audio lang="en"/>${playback?'<subpicture lang="en"/>':''}<pgc><vob file="${movie}" chapters="0"/><vob file="${secondInput}" chapters="0"/></pgc></titles></titleset></dvdauthor>`);
command('dvdauthor',['-x',author]);
const upload=path.join(scratch,'upload');
await mkdir(upload);
const iso=path.join(upload,'movie.iso');
if(process.platform==='darwin')command('hdiutil',['makehybrid','-udf','-udf-volume-name','DVD_FIXTURE','-o',iso,disc]);
else command('genisoimage',['-udf','-dvd-video','-o',iso,disc]);
const isoBytes=(await stat(iso)).size;
await writeFile(path.join(upload,'movie.map'),'# ddrescue fixture\n0 + 1\n0 '+isoBytes+' +\n');
await cp(iso,path.join(upload,'other.iso'));
const inbox=path.join(scratch,'inbox'),batch=path.join(inbox,'Season');
await mkdir(batch,{recursive:true});
await cp(disc,path.join(batch,'Disc 1'),{recursive:true});
await cp(disc,path.join(batch,'Disc 2'),{recursive:true});
await writeFile(path.join(batch,'unused.log'),'unassigned capture report');
await cp(iso,path.join(inbox,'loose.iso'));
await writeFile(path.join(inbox,'loose.log'),'external capture report');
await cp(iso,path.join(inbox,'loose.cut.iso'));
await writeFile(path.join(inbox,'loose.cut.log'),'report for the longer image stem');
await symlink(path.join(scratch,'title.mpg'),path.join(inbox,'unrelated-link'));
const publicPort=await fixturePort(),privatePort=await fixturePort(),lanPort=await fixturePort();
const origin='https://localhost:'+lanPort;
const config=path.join(scratch,'collector.toml');
await writeFile(config,[
 'archive = "'+scratch+'/archive"',
 'state = "'+scratch+'/state"',
 'public_bind = "127.0.0.1:'+publicPort+'"',
 'private_bind = "127.0.0.1:'+privatePort+'"',
 'lan_bind = "127.0.0.1:'+lanPort+'"',
 'local_playback_bind = "127.0.0.1:0"',
 'authentication_origin = "'+origin+'"',
 'allowed_origins = ["'+origin+'"]',
 'tls_names = ["localhost", "127.0.0.1"]',
 'endpoints = ["'+origin+'"]',
 '[exposure]','public_curation = true','public_administration = true',
 '[inboxes]','DVD = "'+inbox+'"','',
].join('\n'));
const password=randomBytes(24).toString('hex');
const setup=spawnSync(serverBinary,['--config',config,'setup','--username','owner'],{input:password,encoding:'utf8'});
assert.equal(setup.status,0,setup.stderr);
let logs='',server,browser,page;
async function start(){
 server=spawn(serverBinary,['--config',config,'serve'],{stdio:['ignore','pipe','pipe']});
 server.stdout.on('data',chunk=>logs+=chunk);server.stderr.on('data',chunk=>logs+=chunk);
 await waitForServer('http://127.0.0.1:'+publicPort+'/healthz',server,{timeout:30000,logs:()=>logs});
}
try{
 await start();
 browser=await chromium.launch({headless:true,...playback?{mode:'chrome'}:{}});
 const context=await browser.newContext({ignoreHTTPSErrors:true,viewport:{width:1360,height:950}});
 page=await context.newPage();page.setDefaultTimeout(30000);
 const errors=[];page.on('pageerror',error=>errors.push(error.message));
 await page.goto(origin);
 await page.getByLabel('Username',{exact:true}).fill('owner');
 await page.getByLabel('Password',{exact:true}).fill(password);
 await page.getByRole('button',{name:'Sign in',exact:true}).click();
 await page.getByRole('button',{name:'Create collection',exact:true}).click();
 const admin=page.getByRole('dialog',{name:'Administration'});
 await admin.getByLabel('Collection name').fill('Video shelf');
 await admin.getByRole('combobox',{name:/Collection type/}).selectOption('org.junk.video');
 await admin.getByRole('button',{name:'Create collection',exact:true}).click();
 await page.getByText('Collection created.',{exact:false}).waitFor();
 await admin.getByRole('button',{name:'Close administration'}).click();
 const collection=await page.evaluate(async()=> (await(await fetch('/api/v1/collection-search?limit=50')).json()).items.find(value=>value.name==='Video shelf').id);
 async function api(url,body){
  return page.evaluate(async({url,body})=>{
   const response=await fetch('/api/v1'+url,{method:body?'POST':'GET',headers:body?{'Content-Type':'application/json','Idempotency-Key':crypto.randomUUID()}:{},body:body?JSON.stringify(body):undefined});
   if(response.status===204)return null;
   const value=await response.json();if(!response.ok)throw Error(JSON.stringify(value));return value;
  },{url,body});
 }
 async function captures(){return (await api('/collections/'+collection+'/captures')).items;}
 await page.goto(origin+'/imports?collection='+collection);
 await page.getByLabel('Choose folders',{exact:true}).setInputFiles(upload);
 await page.getByRole('heading',{name:'Review DVD packages'}).waitFor();
 await page.getByRole('button',{name:'Start import',exact:true}).click();
 await expect.poll(async()=> (await captures()).length,{timeout:60000}).toBe(2);
 const raw=await api('/captures/'+(await captures()).find(row=>row.name?.endsWith('/movie.iso')).id);
 assert.equal(raw.association.item_id,null);
 assert.equal(raw.representations[0].files.find(file=>file.name.endsWith('.map')).visibility,'curators');
 await page.goto(origin+'/imports?collection='+collection+'&item='+encodeURIComponent('capture:'+raw.id));
 await page.getByRole('region',{name:'DVD archives'}).waitFor();
 const inspected=async capture=>(await api('/captures/'+capture.id+'/operations/plan',{operation:'org.junk.video.dvd-structure',operation_version:1,representation_id:capture.representations[0].id,snapshot_id:null,selection:{}})).result;
 await expect.poll(async()=>(await inspected(raw))?.result?.titles?.length??0,{timeout:60000}).toBe(1);
 await page.getByText(/^Title 1 · /).click();
 await page.getByText('00:00:02 · cell',{exact:false}).first().waitFor();
 await page.screenshot({path:path.join(scratch,'dvd-desktop.png'),fullPage:true});
 await page.setViewportSize({width:390,height:844});
 assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth),false);
 await page.screenshot({path:path.join(scratch,'dvd-mobile.png'),fullPage:true});
 await page.setViewportSize({width:1360,height:950});
 // Whole source bytes are available through the capture route.
 const download=await context.request.get(origin+'/api/v1/captures/'+raw.id+'/representations/'+raw.representations[0].id+'/0');
 assert.equal(download.status(),200);
 assert.deepEqual(await download.body(),await readFile(iso));
 await page.goto(origin+'/imports?collection='+collection);
 await page.getByRole('combobox',{name:/^Source/}).selectOption('inbox');
 const chooser=page.getByRole('region',{name:'Inbox package chooser'});
 await chooser.getByLabel('Season',{exact:true}).check();
 await page.getByRole('button',{name:'Review packages',exact:true}).click();
 await page.getByRole('button',{name:'Start import',exact:true}).click();
 await expect.poll(async()=> (await captures()).length,{timeout:60000}).toBe(4);
 const copy=(await captures()).find(value=>value.name?.includes('Disc 1'));
 assert.ok(copy);
 await page.goto(origin+'/imports?collection='+collection+'&item='+encodeURIComponent('capture:'+copy.id));
 await page.getByText('Entry and supplied-copy link',{exact:true}).click();
 await page.getByRole('combobox',{name:/^Original archive/}).selectOption(raw.representations[0].id);
 await page.getByRole('combobox',{name:/^How was this copy made/}).selectOption('made_from_image');
 await page.getByText('Declared layouts agree',{exact:true}).waitFor({timeout:60000});
 await page.getByRole('button',{name:'Inspect DVD',exact:true}).click();
 await page.getByText('Inspection queued.',{exact:true}).waitFor();
 await expect(page.getByRole('combobox',{name:/^Original archive/})).toHaveValue(raw.representations[0].id);
 await page.getByRole('button',{name:'Save association',exact:true}).click();
 await expect.poll(async()=>(await api('/captures/'+copy.id)).supplied_source?.representation_id).toBe(raw.representations[0].id);
 await stopProcess(server);
 await start();await page.reload();
 await page.getByRole('region',{name:'DVD archives'}).waitFor();
 assert.equal((await api('/captures/'+copy.id)).supplied_source.method,'made_from_image');
 // A separately selected ISO can be saved without inspection.
 await page.goto(origin+'/imports?collection='+collection);
 await page.getByLabel('Choose ISO files and sidecars',{exact:true}).setInputFiles(iso);
 await page.getByRole('heading',{name:'Review DVD packages'}).waitFor();
 await page.getByRole('checkbox',{name:/Save originals only/}).check();
 await page.getByRole('button',{name:'Start import',exact:true}).click();
 await expect.poll(async()=> (await captures()).length,{timeout:60000}).toBe(5);
 const known=new Set([raw.id,copy.id]);
 const single=(await captures()).find(row=>row.name==='movie.iso'&&!known.has(row.id));
 assert.ok(single);
 const singleCapture=await api('/captures/'+single.id);
 const plan=await api('/captures/'+single.id+'/operations/plan',{operation:'org.junk.video.dvd-structure',operation_version:1,representation_id:singleCapture.representations[0].id,snapshot_id:null,selection:{}});
 assert.equal(plan.result??null,null,'a save-originals-only import must not be inspected');
 await page.goto(origin+'/imports?collection='+collection+'&item='+encodeURIComponent('capture:'+single.id));
 await page.getByRole('region',{name:'DVD archives'}).waitFor();
 await page.getByRole('button',{name:'Back to Add to library',exact:true}).click();
 await page.getByRole('combobox',{name:/^Source/}).selectOption('inbox');
 await page.getByRole('region',{name:'Inbox package chooser'}).getByLabel('loose.iso',{exact:true}).check();
 await page.getByRole('button',{name:'Review packages',exact:true}).click();
 await page.getByRole('button',{name:'Start import',exact:true}).click();
 await expect.poll(async()=> (await captures()).length,{timeout:60000}).toBe(6);
 const loose=await api('/captures/'+(await captures()).find(row=>row.name==='loose.iso').id);
 assert.deepEqual(loose.representations[0].files.map(file=>file.name),['loose.iso','loose.log']);
 assert.equal(loose.representations[0].files[1].visibility,'curators');
 if(playback){
  const captureUrl='/video?collection='+collection+'&item=';
  const dvdBase='/api/v1/captures/'+raw.id+'/video/'+raw.representations[0].id;
  const streamQuery=new URLSearchParams({revision:String(raw.revision),title:'1',first:'2',last:'2',angle:'1'});
  const trackResponse=await context.request.get(origin+dvdBase+'/tracks?'+streamQuery);
  assert.equal(trackResponse.status(),200,await trackResponse.text());
  const trackChoices=await trackResponse.json();
  assert.deepEqual(trackChoices.audio.map(track=>[track.id,track.language]),[[128,'eng'],[129,'eng']]);
  streamQuery.set('audio','129');
  const response=await context.request.get(origin+dvdBase+'/stream?'+streamQuery);
  assert.equal(response.status(),200,await response.text());
  const sample=path.join(scratch,'decoded-chapter.mp4');
  await writeFile(sample,await response.body());
  const decoded=spawnSync('ffmpeg',['-v','error','-ss','0.4','-i',sample,'-t','1','-ac','1','-ar','8000','-f','s16le','pipe:1']);
  assert.equal(decoded.status,0,decoded.stderr?.toString());
  let crossings=0;
  for(let i=2;i<decoded.stdout.length;i+=2)if(decoded.stdout.readInt16LE(i-2)<=0&&decoded.stdout.readInt16LE(i)>0)crossings++;
  assert.ok(crossings>1730&&crossings<1790,`Selected second English track should be 1760 Hz, got ${crossings}`);
  assert.deepEqual(trackChoices.subtitles.map(track=>track.id),[32]);
  streamQuery.set('subtitle','32');
  const subtitled=await context.request.get(origin+dvdBase+'/stream?'+streamQuery);
  assert.equal(subtitled.status(),200,await subtitled.text());
  const withCue=path.join(scratch,'decoded-cue.mp4');
  await writeFile(withCue,await subtitled.body());
  function centerPixel(file,time='1.0'){
   const result=spawnSync('ffmpeg',['-v','error','-ss',time,'-i',file,'-frames:v','1','-vf','format=rgb24,crop=1:1:360:240','-f','rawvideo','pipe:1']);
   assert.equal(result.status,0,result.stderr?.toString());
   return [...result.stdout];
  }
  const cuePixel=centerPixel(withCue);
  assert.ok(cuePixel.length===3&&cuePixel.every(value=>value>220),'authored bitmap cue was missing');
  assert.ok(centerPixel(withCue,'1.8')[0]<40,'the bitmap cue did not clear');
  assert.ok(centerPixel(sample)[1]>100&&centerPixel(sample)[0]<40,'subtitle Off did not leave the green picture visible');
  streamQuery.delete('subtitle');
  streamQuery.set('preview_ms','600');
  const bounded=await context.request.get(origin+dvdBase+'/stream?'+streamQuery);
  assert.equal(bounded.status(),200,await bounded.text());
  const previewSample=path.join(scratch,'decoded-preview.mp4');
  await writeFile(previewSample,await bounded.body());
  const measured=spawnSync('ffprobe',['-v','error','-show_entries','format=duration','-of','csv=p=0',previewSample],{encoding:'utf8'});
  assert.equal(measured.status,0,measured.stderr);
  assert.ok(Number(measured.stdout)>0.55&&Number(measured.stdout)<0.7,'requested preview exceeded its duration');
  streamQuery.delete('preview_ms');
  streamQuery.set('audio','130');
  assert.equal((await context.request.get(origin+dvdBase+'/stream?'+streamQuery)).status(),400);
  async function uploadItem(itemCollection,module,title,filename){
   const id=crypto.randomUUID();
   async function send(method,url,body){
    const response=await context.request.fetch(origin+'/api/v1'+url,{method,data:body,headers:{'Idempotency-Key':crypto.randomUUID(),Origin:origin}});
    assert.ok(response.ok(),url+': '+await response.text());
    return response.status()===204?null:response.json();
   }
   const item=await send('PUT','/items/'+id,{expected_revision:0,command:{collection_id:itemCollection,title,subtitle:'',identity_link:{kind:'none'},domain:{module,schema_version:1,payload:{}},identity:'unidentified',translations:[],identifiers:[],wishlist:false}});
   const bytes=await readFile(filename);
   const upload=await send('POST','/uploads',{item_id:id,expected_revision:item.revision,files:[{name:path.basename(filename),bytes:bytes.length,sha256:null}]});
   const transferred=await context.request.put(origin+'/api/v1/uploads/'+upload.id+'/files/0?offset=0',{data:bytes,headers:{'Content-Type':'application/octet-stream',Origin:origin}});
   assert.ok(transferred.ok(),await transferred.text());
   await send('POST','/uploads/'+upload.id+'/commit');
   await expect.poll(async()=> (await api('/items/'+id)).captures.length).toBe(1);
   return (await api('/items/'+id)).captures[0];
  }
  const music=await api('/admin/collections',{name:'Playback tones',module:'org.junk.music'});
  const tone=path.join(scratch,'tone.wav');
  command('ffmpeg',['-v','error','-f','lavfi','-i','sine=frequency=440:sample_rate=8000','-t','12','-y',tone]);
  const album=await uploadItem(music.id,'org.junk.music','Fixture tone',tone);
  const user=(await api('/me')).user_id;
  const entry={id:crypto.randomUUID(),itemId:album.association.item_id,collectionId:music.id,album:'Fixture tone',title:'Tone',position:1,representationId:album.representations[0].id,fileIndex:0,mediaType:'audio/wav'};
  await page.evaluate(({user,entry})=>localStorage.setItem('collector.music-queue.v1.'+user,JSON.stringify({tracks:[entry],current:entry.id})),{user,entry});
  await page.goto(origin+captureUrl+raw.id);
  const dock=page.getByRole('region',{name:'Music player'});
  const player=page.getByRole('region',{name:'Video player'});
  await expect(dock).toBeHidden();
  await page.getByRole('button',{name:/^Resume queue/}).click();
  const audio=page.locator('audio');
  await expect.poll(()=>audio.evaluate(element=>!element.paused&&element.currentTime>0.1)).toBe(true);
  await audio.evaluate(element=>element.currentTime=3);
  await page.getByLabel('Start chapter').selectOption('2');
  await page.getByRole('combobox',{name:/^Audio/}).selectOption('129');
  await page.getByRole('button',{name:'Watch',exact:true}).click();
  await expect.poll(()=>page.evaluate(()=>navigator.mediaSession.metadata?.title)).toMatch(/Title 1/);
  assert.equal(await audio.evaluate(element=>element.paused),true);
  const video=player.locator('video');
  await expect.poll(()=>video.evaluate(element=>!element.paused&&element.currentTime>0.1)).toBe(true);
  const held=await video.elementHandle();
  assert.deepEqual(await video.evaluate(element=>{
   const canvas=document.createElement('canvas');canvas.width=1;canvas.height=1;
   const draw=canvas.getContext('2d');draw.drawImage(element,0,0,1,1);
   const [red,green,blue]=draw.getImageData(0,0,1,1).data;
   return {green:green>100&&green>red+50&&green>blue+50};
  }),{green:true});
  await page.getByRole('button',{name:'Library',exact:true}).click();
  await expect(player.getByRole('button',{name:'Expand',exact:true})).toBeVisible();
  assert.equal(await held.evaluate(element=>element===document.querySelector('.video-mini video')&&!element.paused),true);
  await page.setViewportSize({width:390,height:844});
  await expect(player.getByRole('button',{name:'Close',exact:true})).toBeInViewport();
  await player.getByRole('button',{name:'Close',exact:true}).click({trial:true});
  await page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve))));
  await page.screenshot({path:path.join(scratch,'dvd-mini-mobile.png')});
  await player.getByRole('button',{name:'Expand',exact:true}).click();
  await expect(player.getByRole('button',{name:'Back to titles',exact:true})).toBeVisible();
  assert.equal(await held.evaluate(element=>element===document.querySelector('.video-stage video')),true);
  assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth),false);
  await player.getByRole('button',{name:'Back to titles',exact:true}).click();
  assert.deepEqual(await held.evaluate(element=>({paused:element.paused,src:element.getAttribute('src')})),{paused:true,src:null});
  await held.dispose();
  assert.equal(await audio.evaluate(element=>element.paused),true);
  await dock.getByRole('button',{name:'Play',exact:true}).click();
  await expect.poll(()=>audio.evaluate(element=>!element.paused&&element.currentTime>=3)).toBe(true);
  await dock.getByRole('button',{name:'Stop and hide player',exact:true}).click();
  await expect(dock).toBeHidden();
  await page.setViewportSize({width:1360,height:950});
  await page.getByLabel('Start chapter').selectOption('2');
  await page.getByRole('combobox',{name:/^Audio/}).selectOption('129');
  await page.getByText('Save selection',{exact:true}).click();
  await page.getByLabel('Name',{exact:true}).fill('Second chapter');
  await page.getByRole('button',{name:'Save',exact:true}).click();
  await page.getByRole('button',{name:'Second chapter',exact:true}).waitFor();
  await stopProcess(server);
  const rebuilt=spawnSync(serverBinary,['--config',config,'reindex'],{encoding:'utf8',timeout:60000});
  assert.equal(rebuilt.status,0,rebuilt.stderr);
  await start();
  await page.reload();
  await page.getByRole('button',{name:'Second chapter',exact:true}).click();
  await expect(page.getByLabel('Start chapter')).toHaveValue('2');
  await expect(page.getByRole('combobox',{name:/^Audio/})).toHaveValue('129');
  await page.getByRole('button',{name:'Preview',exact:true}).click();
  await expect.poll(()=>video.evaluate(element=>!element.paused&&element.currentTime>0.1)).toBe(true);
  await expect(player).toBeHidden({timeout:8000});
  await page.goto(origin+captureUrl+copy.id);
  await page.getByRole('button',{name:'Watch',exact:true}).click();
  await expect.poll(()=>video.evaluate(element=>!element.paused&&element.currentTime>0.1)).toBe(true);
  await player.getByRole('button',{name:'Chapters',exact:true}).click();
  await player.getByRole('button',{name:/^Chapter 2/}).click();
  await expect.poll(()=>video.evaluate(element=>{
   if(element.paused||element.readyState<2)return false;
   const canvas=document.createElement('canvas');canvas.width=1;canvas.height=1;
   const draw=canvas.getContext('2d');draw.drawImage(element,0,0,1,1);
   const [red,green,blue]=draw.getImageData(0,0,1,1).data;
   return green>100&&green>red+50&&green>blue+50;
  })).toBe(true);
  await expect(player.getByRole('slider',{name:'Seek video'})).toBeInViewport();
  await page.screenshot({path:path.join(scratch,'dvd-stage.png')});
  await player.getByRole('button',{name:'Audio & subtitles',exact:true}).click();
  const switched=page.waitForResponse(response=>{
   const url=new URL(response.url());
   return url.pathname.endsWith('/stream')&&url.searchParams.get('audio')==='129';
  });
  await player.getByRole('combobox',{name:'Audio',exact:true}).selectOption('129');
  const switchedResponse=await switched;
  assert.equal(switchedResponse.status(),200);
  assert.equal(new URL(switchedResponse.url()).searchParams.get('first'),'2');

  await player.getByRole('button',{name:'Back to titles',exact:true}).click();
  const encoded=await uploadItem(collection,'org.junk.video','Encoded episode',sample);
  await page.goto(origin+captureUrl+encoded.id);
  await page.getByRole('button',{name:'Watch',exact:true}).click();
  await expect.poll(()=>video.evaluate(element=>!element.paused&&element.currentTime>0.1)).toBe(true);
  assert.match(await video.evaluate(element=>element.currentSrc),/\/files\/0$/);
  assert.equal((await context.request.get(origin+new URL(await video.evaluate(element=>element.currentSrc)).pathname,{headers:{Range:'bytes=0-9'}})).status(),206);
  await player.getByRole('button',{name:'Close video',exact:true}).click();
  const viewerName='dvd-viewer';
  const viewerPassword=randomBytes(24).toString('hex');
  const viewerUser=await api('/admin/users',{username:viewerName,password:viewerPassword,administrator:false});
  await api('/admin/grants',{collection_id:collection,user_id:viewerUser.user_id,role:'viewer'});
  const viewerContext=await browser.newContext({ignoreHTTPSErrors:true});
  const viewer=await viewerContext.newPage();
  await viewer.goto(origin+captureUrl+raw.id);
  await viewer.getByLabel('Username',{exact:true}).fill(viewerName);
  await viewer.getByLabel('Password',{exact:true}).fill(viewerPassword);
  await viewer.getByRole('button',{name:'Sign in',exact:true}).click();
  await viewer.getByRole('button',{name:'Second chapter',exact:true}).click();
  await expect(viewer.getByText('Save selection',{exact:true})).toHaveCount(0);
  await viewer.getByRole('button',{name:'Watch',exact:true}).click();
  const viewerVideo=viewer.locator('video');
  await expect.poll(()=>viewerVideo.evaluate(element=>!element.paused&&element.currentTime>0.1)).toBe(true);
  const owned=await viewerVideo.elementHandle();
  const grants=(await api('/collections/'+collection+'/grants')).items;
  const revision=grants.find(grant=>grant.username===viewerName).revision;
  const denied=await context.request.delete(origin+'/api/v1/collections/'+collection+'/grants/'+viewerName+'?expected_revision='+revision,{
   headers:{Origin:origin,'Idempotency-Key':crypto.randomUUID()},
  });
  assert.ok(denied.ok(),await denied.text());
  await viewer.getByRole('region',{name:'Video player'}).getByRole('alert').waitFor({timeout:10000});
  assert.deepEqual(await owned.evaluate(element=>({paused:element.paused,src:element.getAttribute('src')})),{paused:true,src:null});
  await owned.dispose();
  await viewerContext.close();
  console.log('DVD playback passed authored chapter frames, same-language track tone, music handoff, mini-player, saved selection, preview, folder and encoded copy.');
 }
 assert.deepEqual(errors,[]);
 console.log('DVD ingest passed bulk ISO upload, single and bulk inbox intake, declared chapters, original download, copy link and comparison, restart, save-originals-only ISO intake and narrow-layout checks. Screenshots: '+scratch);
}catch(error){
 if(page)console.error(await page.locator('body').ariaSnapshot({timeout:2000}).catch(()=> '[browser diagnostic unavailable]'));
 console.error(logs.slice(-10000));
 throw error;
}finally{
 await browser?.close();
 await stopProcess(server);
}
