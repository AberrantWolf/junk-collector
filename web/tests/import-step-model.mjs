// Model tests for the one status a Review row shows for an import: each step
// the server reports gets its own name, the same name Activity and the import
// panel use, and nothing is named that the server did not report.
import {fileURLToPath} from 'node:url';
import {build} from 'esbuild';
import assert from 'node:assert/strict';
const source=fileURLToPath(new URL('../src/',import.meta.url));
const result=await build({stdin:{contents:`export {importStep,importPhaseStep,workingImportStep} from './import-step';export {presentationLabel} from './presentation-labels';`,resolveDir:source,loader:'ts'},bundle:true,write:false,format:'esm',platform:'neutral',mainFields:['module','main'],define:{'process.env.NODE_ENV':'"production"'},alias:{'@collector/runtime':source+'runtime.ts'}});
const model=await import('data:text/javascript;base64,'+Buffer.from(result.outputFiles[0].text).toString('base64'));
const {importStep,importPhaseStep,workingImportStep,presentationLabel}=model;

const summary=(extra={})=>({phase:'staging',source:'browser',outcome:'active',work:[],capture_revision:null,permissions:{can_resume_upload:false},...extra});
const work=(kind,state='running',phase='running')=>({kind,state,phase,jobs:1,shared:false});

// Each step before the originals are saved has its own name, and that name is
// the one Activity and the import panel give the same phase.
const steps=[
 summary({phase:'staging',source:'browser'}),
 summary({phase:'staging',source:'inbox',work:[work('import_staging','running','staging_inbox')]}),
 summary({phase:'analyzing',work:[work('import_analysis')]}),
 summary({phase:'publishing',work:[work('import_publication')]}),
];
const names=steps.map(importStep);
assert.equal(new Set(names).size,steps.length,`every step has its own name: ${names.join(', ')}`);
for(const step of steps)assert.equal(importStep(step),importPhaseStep(step.phase,step.source),`${step.phase} from ${step.source} is named as other screens name it`);
// A guided import waiting for its queued "save originals" task is on that
// step; it does not need the person.
const queuedSave=summary({phase:'awaiting_review',work:[work('import_publication','queued','queued')]});
assert.equal(importStep(queuedSave),importPhaseStep('publishing',queuedSave.source));
assert.notEqual(importStep(queuedSave),importStep(summary({phase:'awaiting_review'})));
// Copying from a server folder is never called an upload.
assert.notEqual(importPhaseStep('staging','inbox'),importPhaseStep('staging','browser'));
assert.equal(importPhaseStep('staging','inbox'),presentationLabel('staging_inbox'),'the import step is named as the copy task is');
// A task (no source) keeps its own phase's name.
assert.equal(importPhaseStep('hashing',undefined),presentationLabel('hashing'));

// After the originals are saved, the step is the task the server runs, named
// as Activity names that task; with no task reported, no task is named.
const lookup=summary({phase:'published',capture_revision:3,work:[work('metadata_resolution')]});
assert.equal(importStep(lookup),presentationLabel('metadata_resolution'));
const format=summary({phase:'published',capture_revision:3,work:[work('music_derivative')]});
assert.equal(importStep(format),presentationLabel('music_derivative'));
assert.notEqual(importStep(lookup),importStep(format),'looking up names and making the extra format are different steps');
const unknownTask=summary({phase:'published',capture_revision:3,work:[work('some_future_task')]});
assert.equal(importStep(unknownTask),importStep(summary({phase:'published',capture_revision:3})),'a task the browser has no name for is not given a made-up one');

// What the import waits for, or how it ended, wins over the step it stopped on.
const paused=summary({permissions:{can_resume_upload:true}});
const failedCopy=summary({source:'inbox',outcome:'failed'});
const failedAfterSave=summary({phase:'published',outcome:'failed',capture_revision:2});
const needsYou=summary({phase:'awaiting_review'});
const done=summary({phase:'published',outcome:'succeeded',capture_revision:2});
for(const ended of [paused,failedCopy,failedAfterSave,needsYou,done])for(const step of steps)assert.notEqual(importStep(ended),importStep(step),`${JSON.stringify(ended)} is not shown as a step in progress`);
assert.notEqual(importStep(failedCopy),importStep(failedAfterSave),'a failure says whether the originals were saved');

// Activity names a working import's step from the same phase, source and
// first task, so both screens agree on every step.
for(const step of [...steps,queuedSave,lookup,format])assert.equal(workingImportStep(step.phase,step.source,step.work[0]?.kind),importStep(step),`Activity and Review agree on ${JSON.stringify(step)}`);
console.log('import step model ok');
