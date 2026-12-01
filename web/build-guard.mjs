import path from 'node:path';
import { fileURLToPath } from 'node:url';

// The esbuild plugin for lazily loaded files (curation.js and the others).
// They share app.js's copy of React and of the app's shared state through
// '@collector/runtime', which this maps to the external /app.js. Importing
// any of the shared files or React directly would bundle a second copy (a
// second, empty collection type registry or play queue; a second React that
// breaks hooks), so the build fails instead. Paths are compared after
// resolving, so './sub/../runtime' or '../src/runtime.ts' is caught too.
const source = path.dirname(fileURLToPath(import.meta.url)) + '/src';
const shared = [
  'shared/runtime',
  'shared/collection-types',
  'player/music-queue',
  'shared/uploads',
  'player/playback-preference',
  'player/digital-submissions',
  'shared/operation-scope',
  'shared/use-operation-scope',
  'shared/lazy-management',
].map((name) => path.join(source, name));
// React itself and React DOM hold state, so a second copy breaks hooks.
// The JSX helpers (react/jsx-runtime) hold none and may be bundled.
const sharedPackages = /^(react|react-dom(\/.*)?)$/;
const extensions = ['', '.ts', '.tsx', '.js', '.mjs'];

export function sharedRuntimeGuard({ shared: files = shared } = {}) {
  return {
    name: 'collector-runtime',
    setup(b) {
      b.onResolve({ filter: /^@collector\/runtime$/ }, () => ({ path: '/app.js', external: true }));
      b.onResolve({ filter: sharedPackages }, (args) => ({
        errors: [
          {
            text: `${args.importer} imports ${args.path}; import React from '@collector/runtime' so app.js and lazy files share one copy.`,
          },
        ],
      }));
      b.onResolve({ filter: /^\.{1,2}\// }, (args) => {
        const resolved = path.resolve(args.resolveDir, args.path);
        const bare = extensions.reduce(
          (value, extension) =>
            extension && value.endsWith(extension) ? value.slice(0, -extension.length) : value,
          resolved,
        );
        if (files.includes(bare))
          return {
            errors: [
              {
                text: `${args.importer} imports ${args.path}; import it from '@collector/runtime' so app.js and lazy files share one copy.`,
              },
            ],
          };
        return undefined;
      });
    },
  };
}
