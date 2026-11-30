import {build} from 'esbuild';
import {readFile,writeFile} from 'node:fs/promises';
import {sourceDigest} from './source-digest.mjs';
import {sharedRuntimeGuard} from './build-guard.mjs';
await build({entryPoints:['src/app.tsx'],bundle:true,minify:true,format:'esm',outfile:'dist/app.js',define:{'process.env.NODE_ENV':'"production"'}});
await build({entryPoints:['src/playback-sw.ts'],bundle:true,minify:true,format:'iife',outfile:'dist/playback-sw.js'});
// Lazily loaded entrypoints use the React instance and shared state that
// app.js exports (see build-guard.mjs).
for(const entry of ['curation','administration','security','collection-access','library-metadata','library-imports','library-preparation','library-activity','purchase-inbox']) await build({entryPoints:[`src/${entry}.tsx`],bundle:true,minify:true,format:'esm',outfile:`dist/${entry}.js`,plugins:[sharedRuntimeGuard()],jsxFactory:'React.createElement',jsxFragment:'React.Fragment',jsx:'transform'});
const styles=['app','assets','imports','jobs','music-tracks','metadata-review','dialog'];
await writeFile('dist/app.css',(await Promise.all(styles.map(name=>readFile(`src/${name}.css`,'utf8')))).join('\n'));
// Lets the server build refuse (or redo) a build from outdated assets.
await writeFile('dist/source-digest',sourceDigest()+'\n');
