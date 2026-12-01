// Bundles one web/src module for plain Node and returns its exports.
// Unit tests must not quietly start depending on the browser or the network, so
// the bundle is refused when it pulls in React, a .tsx component or the shared
// browser runtime. A test that deliberately checks one of those passes
// { allow: ['runtime'] }, { allow: ['runtime-stub'] }, { allow: ['react'] }, or
// { allow: ['tsx'] }.
import { build } from 'esbuild';
import path from 'node:path';

const source = path.resolve(import.meta.dirname, '../../src');
const cache = new Map();

export function loadSource(name, { allow = [] } = {}) {
  const key = [name, ...allow].join('+');
  if (!cache.has(key)) cache.set(key, bundle({ entry: name }, new Set(allow)));
  return cache.get(key);
}

export function loadVirtualSource(contents, { allow = [] } = {}) {
  return bundle({ contents }, new Set(allow));
}

async function bundle(target, allow) {
  const plugins = allow.has('runtime')
    ? []
    : allow.has('runtime-stub')
      ? [
          {
            name: 'runtime-stub',
            setup(b) {
              b.onResolve({ filter: /^@collector\/runtime$/ }, () => ({
                path: '@collector/runtime',
                namespace: 'stub',
              }));
              b.onLoad({ filter: /.*/, namespace: 'stub' }, () => ({
                contents: 'export default {};',
                loader: 'js',
              }));
            },
          },
        ]
      : [
          {
            name: 'runtime-alias',
            setup(b) {
              b.onResolve({ filter: /^@collector\/runtime$/ }, () => ({
                path: '@collector/runtime',
                namespace: 'forbidden',
              }));
              b.onLoad({ filter: /.*/, namespace: 'forbidden' }, () => ({ contents: '' }));
            },
          },
        ];
  const entry = target.entry
    ? {
        entryPoints: [
          path.join(
            source,
            /\.(?:ts|tsx)$/.test(target.entry) ? target.entry : `${target.entry}.ts`,
          ),
        ],
      }
    : {
        stdin: {
          contents: target.contents,
          resolveDir: source,
          loader: 'ts',
        },
      };
  const result = await build({
    ...entry,
    bundle: true,
    write: false,
    metafile: true,
    platform: 'node',
    format: 'esm',
    logLevel: 'silent',
    define: { 'process.env.NODE_ENV': '"production"' },
    alias: allow.has('runtime')
      ? { '@collector/runtime': path.join(source, 'shared/runtime.ts') }
      : undefined,
    plugins,
  });
  const forbidden = Object.keys(result.metafile.inputs).filter(
    (input) =>
      input.startsWith('forbidden:') ||
      (!allow.has('tsx') && input.endsWith('.tsx')) ||
      (!allow.has('react') && /(^|\/)node_modules\/(react|react-dom|scheduler)\//.test(input)) ||
      (!allow.has('runtime') && /(^|\/)src\/shared\/runtime\.ts$/.test(input)),
  );
  if (forbidden.length) {
    const label = target.entry ?? '<virtual>';
    throw Error(
      `${label} pulls in browser-only code, so it can't be unit tested in Node: ${forbidden.join(', ')}`,
    );
  }
  return import(
    'data:text/javascript;base64,' + Buffer.from(result.outputFiles[0].text).toString('base64')
  );
}
