import {fileURLToPath} from 'node:url';
import {runJourneys} from './support/runtime.mjs';
import {isModelTest,modelTestsNamed} from './support/model-tests.mjs';
import scripts from './journeys.json' with {type:'json'};
// Model tests run through run-models.mjs (`npm run test:models`), found by file name.
const listed=Object.keys(scripts).filter(name=>isModelTest(`${scripts[name]}.mjs`));
if(listed.length)throw Error(`journeys.json lists model tests (${listed.join(', ')}); remove them, test:models finds them by name`);
const args=process.argv.slice(2);const list=args.includes('--list');
const requested=args.filter(arg=>arg!=='--list');const selected=requested.length?requested:Object.keys(scripts).filter(name=>name!=='scale');
for(const name of selected.filter(name=>!Object.hasOwn(scripts,name))){
 if(modelTestsNamed(name).length)throw Error(`${name} is a model test, not a browser journey; run it with: npm --prefix web run test:models -- ${name}`);
 throw Error(`Unknown test suite: ${name}`);
}
if(list){for(const name of new Set(selected))console.log(name);process.exit(0);}
const failures=await runJourneys([...new Set(selected)].map(name=>({
 name,command:process.execPath,args:[fileURLToPath(new URL(`./${scripts[name]}.mjs`,import.meta.url))],
 options:{stdio:'inherit',env:{...process.env,...name==='scale'?{COLLECTOR_SCALE_COUNT:'3000'}:{}}},
 // Intake combines review, cleanup and paced provider settlement.
 timeout:name==='scale'?1800000:['integration','intake-review'].includes(name)?600000:180000,
})));
if(failures.length){
 console.error(`Failed journeys: ${failures.map(({name})=>name).join(', ')}`);
 process.exitCode=1;
}
