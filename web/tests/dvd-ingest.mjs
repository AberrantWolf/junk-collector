import {chromium,expect} from './support/browser.mjs';
import {fixturePort,spawn,spawnSync,stopProcess,waitForServer,serverBinary} from './support/runtime.mjs';
import {mkdtemp,mkdir,writeFile,readFile,cp,stat,symlink} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';
import {randomBytes} from 'node:crypto';

const scratch=await mkdtemp(path.join(tmpdir(),'collector-dvd-'));
function command(program,args,env={}){
 const result=spawnSync(program,args,{encoding:'utf8',timeout:60000,env:{...process.env,...env}});
 assert.equal(result.status,0,program+' failed: '+result.stderr);
}
const disc=path.join(scratch,'authored');
const movie=path.join(scratch,'title.mpg');
command('ffmpeg',['-hide_banner','-loglevel','error','-f','lavfi','-i','color=c=blue:s=720x480:r=30000/1001','-f','lavfi','-i','sine=frequency=440:sample_rate=48000','-t','4','-target','ntsc-dvd','-aspect','4:3','-y',movie]);
command('dvdauthor',['-o',disc,'-t','-c','0,2',movie]);
command('dvdauthor',['-o',disc,'-T'],{VIDEO_FORMAT:'NTSC'});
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
 browser=await chromium.launch({headless:true});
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
 await page.getByText('Title 1 · 00:00:04',{exact:false}).waitFor({timeout:60000});
 await page.getByText('Title 1 · 00:00:04',{exact:false}).click();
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
 await expect(page.getByText('2 packages',{exact:false})).toBeVisible();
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
 await page.getByText('Archive updated.',{exact:false}).waitFor();
 assert.equal((await api('/captures/'+copy.id)).supplied_source.representation_id,raw.representations[0].id);
 await stopProcess(server);
 await start();await page.reload();
 await page.getByRole('region',{name:'DVD archives'}).waitFor();
 assert.equal((await api('/captures/'+copy.id)).supplied_source.method,'made_from_image');
 // Guided single-package intake can retain a separately selected ISO without an inspection.
 await page.goto(origin+'/?collection='+collection);
 await page.getByRole('button',{name:'Add / import',exact:true}).click();
 const guided=page.getByRole('dialog',{name:'Add or import'});
 await guided.getByText('Choose individual files instead',{exact:true}).click();
 await guided.getByLabel('Files',{exact:true}).setInputFiles(iso);
 await guided.getByRole('button',{name:'Preview import',exact:true}).click();
 await guided.getByLabel('Save originals only',{exact:true}).check();
 await guided.getByRole('button',{name:'Save 1 package',exact:true}).click();
 await expect.poll(async()=> (await captures()).length,{timeout:60000}).toBe(5);
 await guided.getByRole('link',{name:'Open archive',exact:true}).click();
 await page.getByRole('region',{name:'DVD archives'}).waitFor();
 await page.getByText('Not inspected',{exact:true}).waitFor();
 await page.getByRole('button',{name:'Back to imports',exact:true}).click();
 await page.getByRole('combobox',{name:/^Source/}).selectOption('inbox');
 await page.getByRole('region',{name:'Inbox package chooser'}).getByLabel('loose.iso',{exact:true}).check();
 await page.getByRole('button',{name:'Review packages',exact:true}).click();
 await page.getByRole('button',{name:'Start import',exact:true}).click();
 await expect.poll(async()=> (await captures()).length,{timeout:60000}).toBe(6);
 const loose=await api('/captures/'+(await captures()).find(row=>row.name==='loose.iso').id);
 assert.deepEqual(loose.representations[0].files.map(file=>file.name),['loose.iso','loose.log']);
 assert.equal(loose.representations[0].files[1].visibility,'curators');
 assert.deepEqual(errors,[]);
 console.log('DVD ingest passed bulk ISO upload, single and bulk inbox intake, declared chapters, original download, copy link and comparison, restart, guided preservation-only intake and narrow-layout checks. Screenshots: '+scratch);
}catch(error){
 console.error(logs.slice(-10000));
 throw error;
}finally{
 await browser?.close();
 await stopProcess(server);
}
