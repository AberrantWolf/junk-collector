// Model tests are plain Node tests of web logic: no browser, no server.
// They are found by file name, so adding one needs no list edit: put it
// directly in web/tests/ with a name ending in `-model.mjs`.
import { readdirSync } from 'node:fs';
import path from 'node:path';

export const testsDir = path.resolve(import.meta.dirname, '..');
export const isModelTest = (file) => path.basename(file).endsWith('-model.mjs');
// Absolute paths of every model test, sorted so runs are repeatable.
export const modelTests = () =>
  readdirSync(testsDir, { withFileTypes: true })
    .filter((entry) => entry.isFile() && isModelTest(entry.name))
    .map((entry) => path.join(testsDir, entry.name))
    .sort();
// Model tests whose file name (without `.mjs`) contains `name`, so `queue`
// picks music-queue-model.mjs.
export const modelTestsNamed = (name) =>
  modelTests().filter((file) => path.basename(file, '.mjs').includes(name));
