// Runs every model test (web/tests/*-model.mjs) in parallel via Node's built-in
// test runner (`node --test`). With names (`npm run test:models -- queue labels`),
// runs only the model tests whose file name contains one of them.
import { spawnSync } from 'node:child_process';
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
const result = spawnSync(process.execPath, ['--test', ...files], { stdio: 'inherit' });
if (result.error) {
  console.error(result.error);
  process.exit(1);
}
process.exitCode = result.status ?? 1;
