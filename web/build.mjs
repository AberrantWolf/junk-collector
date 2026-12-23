import { build } from 'esbuild';
import { copyFile, mkdir, readFile, writeFile } from 'node:fs/promises';
import { sharedRuntimeGuard } from './build-guard.mjs';
await mkdir('dist', { recursive: true });
await copyFile('index.html', 'dist/index.html');
await build({
  entryPoints: ['src/shell/app.tsx'],
  bundle: true,
  minify: true,
  format: 'esm',
  outfile: 'dist/app.js',
  define: { 'process.env.NODE_ENV': '"production"' },
});
await build({
  entryPoints: ['src/player/playback-sw.ts'],
  bundle: true,
  minify: true,
  format: 'iife',
  outfile: 'dist/playback-sw.js',
});
// Lazily loaded entrypoints use the React instance and shared state that
// app.js exports (see build-guard.mjs).
const lazyEntries = {
  curation: 'src/entry/curation.tsx',
  administration: 'src/settings/administration.tsx',
  security: 'src/settings/security.tsx',
  'collection-access': 'src/settings/collection-access.tsx',
  'library-metadata': 'src/review/library-metadata.tsx',
  'library-imports': 'src/imports/library-imports.tsx',
  'library-preparation': 'src/library/library-preparation.tsx',
  'library-activity': 'src/library/library-activity.tsx',
  'purchase-inbox': 'src/imports/purchase-inbox.tsx',
};
for (const [entry, source] of Object.entries(lazyEntries))
  await build({
    entryPoints: [source],
    bundle: true,
    minify: true,
    format: 'esm',
    outfile: `dist/${entry}.js`,
    plugins: [sharedRuntimeGuard()],
    jsxFactory: 'React.createElement',
    jsxFragment: 'React.Fragment',
    jsx: 'transform',
  });
const styles = [
  'src/shared/app.css',
  'src/library/library.css',
  'src/review/review.css',
  'src/settings/settings.css',
  'src/entry/entry.css',
  'src/entry/assets.css',
  'src/imports/imports.css',
  'src/library/jobs.css',
  'src/entry/music-tracks.css',
  'src/entry/metadata-review.css',
  'src/shared/dialog.css',
];
await writeFile(
  'dist/app.css',
  (await Promise.all(styles.map((file) => readFile(file, 'utf8')))).join('\n'),
);
