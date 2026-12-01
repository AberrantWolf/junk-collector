// Runs every model test (web/tests/*-model.mjs), each in its own Node process.
// With names (`npm run test:models -- queue labels`), runs only the model tests
// whose file name contains one of them. Exits non-zero if any test fails, if
// none are found, or if a name matches no model test.
import path from 'node:path';
import { runJourneys } from './support/runtime.mjs';
import { modelTests, modelTestsNamed } from './support/model-tests.mjs';
const names = process.argv.slice(2);
const unmatched = names.filter((name) => !modelTestsNamed(name).length);
if (unmatched.length) {
  console.error(`No model test name contains: ${unmatched.join(', ')}`);
  process.exit(1);
}
const files = names.length ? [...new Set(names.flatMap(modelTestsNamed))].sort() : modelTests();
if (!files.length) {
  console.error('No model tests found (web/tests/*-model.mjs)');
  process.exit(1);
}
const failures = await runJourneys(
  files.map((file) => ({
    name: path.basename(file, '.mjs'),
    command: process.execPath,
    args: [file],
    options: { stdio: 'inherit' },
    timeout: 180000,
  })),
);
console.log(`Ran ${files.length} model tests`);
if (failures.length) {
  console.error(`Failed model tests: ${failures.map(({ name }) => name).join(', ')}`);
  process.exitCode = 1;
}
