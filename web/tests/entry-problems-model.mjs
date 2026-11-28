import {fileURLToPath} from 'node:url';
import {build} from 'esbuild';
import assert from 'node:assert/strict';
const result=await build({entryPoints:[fileURLToPath(new URL('../src/entry-problems.ts',import.meta.url))],bundle:true,write:false,format:'esm'});
const {problemFix}=await import('data:text/javascript;base64,'+Buffer.from(result.outputFiles[0].text).toString('base64'));

// The problem strip shows a button for a way out only when it works from
// the entry page; each button either does the fix or opens where it is made.
const plain={tracks:false,settings:[]};
const listens={tracks:true,settings:[]};
const none={};
const fix=(action,reason=none,context=plain)=>problemFix(reason,action,context);

// Accepting is done by the strip itself, for either accept-like way out.
assert.deepEqual(fix('accept_as_is'),{kind:'accept'});
assert.deepEqual(fix('keep_files_only'),{kind:'accept'});

// Retry needs to know what to retry; a stopped import retries through the
// import, keeping the job that failed.
assert.equal(fix('retry'),undefined,'retry with nothing named has no button');
assert.deepEqual(fix('retry',{job_id:'j1'}),{kind:'retry',job:'j1'});
assert.deepEqual(fix('retry',{import_id:'i1',job_id:'j1'}),{kind:'retry',import:'i1',job:'j1'});
assert.deepEqual(fix('retry',{import_id:'i1'}),{kind:'retry',import:'i1',job:undefined});

// Discarding names one import; without one there is nothing to discard.
assert.equal(fix('discard_import'),undefined);
assert.deepEqual(fix('discard_import',{import_id:'i1'}),{kind:'discard',import:'i1'});

// Deleting goes through the page menu's dialog, never straight to the server.
assert.deepEqual(fix('delete'),{kind:'remove'});

// Name, match and cover are on the Identity tab, each at its own section.
assert.deepEqual(fix('choose_match'),{kind:'place',tab:'identity',section:'fix-match',fallback:undefined});
assert.deepEqual(fix('search'),{kind:'place',tab:'identity',section:'fix-search',fallback:'fix-match'},'search falls back to the match list where a type has no search');
assert.equal(fix('name_it').section,'fix-name');
assert.equal(fix('use_match_name').section,'fix-name');
assert.equal(fix('add_cover').section,'fix-cover');

// Track choices open Edit tracks, but only on an entry with a track list.
assert.equal(fix('edit_tracks'),undefined,'no track list, no Edit tracks button');
assert.equal(fix('number_discs'),undefined);
assert.deepEqual(fix('edit_tracks',none,listens),{kind:'tracks'});
assert.deepEqual(fix('number_discs',none,listens),{kind:'tracks'});

// Files tab places.
assert.deepEqual(fix('extra_formats'),{kind:'place',tab:'files',section:'entry-extra-formats'});
assert.deepEqual(fix('check_again'),{kind:'place',tab:'files',section:'entry-imports'},'AccurateRip is checked again from each import');
assert.deepEqual(fix('verify_files'),{kind:'verify'},'the files are checked again by the strip itself');

// An import's own page in Activity, when the reason names the import.
assert.deepEqual(fix('open_import',{import_id:'i1'}),{kind:'work',work:'import:i1'});
assert.deepEqual(fix('open_import'),{kind:'place',tab:'files',section:'entry-imports'},'without an import, the entry\'s imports');
assert.deepEqual(fix('resume_upload',{import_id:'i1'}),{kind:'work',work:'import:i1'});
assert.equal(fix('resume_upload'),undefined,'resuming needs the import');
assert.deepEqual(fix('choose_main_file',{import_id:'i1'}),{kind:'work',work:'import:i1'});
assert.equal(fix('choose_main_file'),undefined);

// Grouping with other entries is decided in Review.
assert.deepEqual(fix('group_album'),{kind:'review'});
assert.deepEqual(fix('keep_separate'),{kind:'review'});

// A type's own way out opens the Settings section that names it, only for
// someone allowed to use that section.
const catalogs=allowed=>({tracks:false,settings:[{section:'games/catalogs',fixes:['game_catalogs'],allowed}]});
assert.deepEqual(fix('game_catalogs',none,catalogs(true)),{kind:'settings',section:'games/catalogs'});
assert.equal(fix('game_catalogs',none,catalogs(false)),undefined,'no button for a section the person cannot open');
assert.equal(fix('game_catalogs'),undefined,'no section offers it, no button');
assert.equal(fix('something_new'),undefined,'an unknown way out gets no button');
console.log('Problem strip buttons do their fix or open its place, and only when one exists.');
