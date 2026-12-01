// The lazy-build guard (build-guard.mjs) refuses files that would bundle a
// second copy of shared state, however the import is spelled, and lets the
// '@collector/runtime' import through.
import assert from 'node:assert/strict';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import { sharedRuntimeGuard } from '../build-guard.mjs';

const fixture = (name) => fileURLToPath(new URL(`./fixtures/build-guard/${name}`, import.meta.url));
const attempt = (name) =>
  build({
    entryPoints: [fixture(name)],
    bundle: true,
    write: false,
    format: 'esm',
    logLevel: 'silent',
    plugins: [sharedRuntimeGuard()],
  });

test('lazy-build guard rejects forbidden imports and allows @collector/runtime', async () => {
  for (const [name, shown] of [
    ['shared-by-path.ts', 'collection-types'],
    ['shared-with-extension.ts', 'uploads.ts'],
    ['bare-react.ts', 'react'],
  ]) {
    await assert.rejects(
      attempt(name),
      (error) => {
        assert.ok(
          error.errors.some(
            (value) => value.text.includes(shown) && value.text.includes('@collector/runtime'),
          ),
          `${name}: ${error.message}`,
        );
        return true;
      },
      `${name} must fail the build`,
    );
  }
  const allowed = await attempt('through-runtime.ts');
  assert.ok(allowed.outputFiles[0].text.includes('/app.js'), 'the runtime import stays external');
  assert.ok(
    !allowed.outputFiles[0].text.includes('registerTypeComponents'),
    'no copy of the registry is bundled',
  );
});

test('lazy-build guard rejects every guarded shared module regardless of import spelling', async () => {
  for (const shared of [
    'shared/runtime',
    'shared/collection-types',
    'player/music-queue',
    'shared/uploads',
    'player/playback-preference',
    'player/digital-submissions',
    'shared/operation-scope',
    'shared/use-operation-scope',
    'shared/lazy-management',
  ]) {
    for (const spelling of [
      `../../../src/${shared}`,
      `../../../src/${shared}.ts`,
      `../../../src/${shared}.tsx`,
      `../../../src/./${shared}`,
    ]) {
      const resolved = await build({
        stdin: {
          contents: `import * as shared from '${spelling}';export default shared;`,
          resolveDir: fixture(''),
          loader: 'ts',
        },
        bundle: true,
        write: false,
        format: 'esm',
        logLevel: 'silent',
        plugins: [sharedRuntimeGuard()],
      }).then(
        () => true,
        () => false,
      );
      assert.equal(resolved, false, `${spelling} must fail the build`);
    }
  }
});
