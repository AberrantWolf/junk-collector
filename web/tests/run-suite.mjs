import { availableParallelism } from 'node:os';
import { fileURLToPath } from 'node:url';
import { runJourneys } from './support/runtime.mjs';
import { isModelTest, modelTestsNamed } from './support/model-tests.mjs';
import listed from './journeys.json' with { type: 'json' };
// Each journey names a script, and optionally environment settings that pick
// one scenario inside it, a longer time limit, or `"suite": false` to leave it
// out of a plain `npm test` (because it is long, or repeats part of another).
const journeys = Object.fromEntries(
  Object.entries(listed).map(([name, value]) => [
    name,
    typeof value === 'string' ? { script: value } : value,
  ]),
);
// Model tests run through run-models.mjs (`npm run test:models`), found by file name.
const models = Object.keys(journeys).filter((name) => isModelTest(`${journeys[name].script}.mjs`));
if (models.length)
  throw Error(
    `journeys.json lists model tests (${models.join(', ')}); remove them, test:models finds them by name`,
  );
// These measure timing or play real audio, so they run alone after the others.
const serial = new Set([
  'cd-library',
  'opus-preparation',
  'local-playback',
  'scale',
  'library-paging',
  'remote-media',
]);
const args = process.argv.slice(2);
const list = args.includes('--list');
const requested = args.filter((arg) => arg !== '--list');
const selected = requested.length
  ? requested
  : Object.keys(journeys).filter((name) => journeys[name].suite !== false);
for (const name of selected.filter((name) => !Object.hasOwn(journeys, name))) {
  if (modelTestsNamed(name).length)
    throw Error(
      `${name} is a model test, not a browser journey; run it with: npm --prefix web run test:models -- ${name}`,
    );
  throw Error(`Unknown journey: ${name}. Known: ${Object.keys(journeys).join(', ')}`);
}
if (list) {
  for (const name of new Set(selected)) console.log(name);
  process.exit(0);
}
const jobs = Number(
  process.env.COLLECTOR_TEST_JOBS || Math.max(1, Math.floor(availableParallelism() / 2)),
);
if (!Number.isSafeInteger(jobs) || jobs < 1)
  throw Error('COLLECTOR_TEST_JOBS must be a positive whole number');
const started = Date.now();
const buildSpec = (name) => {
  const { script, env = {}, timeout = 180000 } = journeys[name];
  return {
    name,
    serial: serial.has(name),
    timeout,
    command: process.execPath,
    args: [fileURLToPath(new URL(`./${script}.mjs`, import.meta.url))],
    options: { stdio: 'inherit', env: { ...process.env, ...env } },
  };
};
let failures = await runJourneys([...new Set(selected)].map(buildSpec), { jobs });
const flaky = [];
if (failures.length && process.env.COLLECTOR_NO_RETRY !== '1') {
  const retryNames = failures.map(({ name }) => name);
  console.log(`Retrying ${retryNames.length} failed journey(s) serially: ${retryNames.join(', ')}`);
  const retryFailures = await runJourneys(
    retryNames.map((name) => ({ ...buildSpec(name), serial: true })),
    { jobs: 1 },
  );
  const stillFailed = new Set(retryFailures.map(({ name }) => name));
  for (const name of retryNames) {
    if (!stillFailed.has(name)) flaky.push(name);
  }
  failures = retryFailures;
}
console.log(
  `${selected.length} journeys in ${((Date.now() - started) / 1000).toFixed(1)}s, ${jobs} at a time`,
);
if (flaky.length) {
  console.warn(`Flaky journeys (passed on retry): ${flaky.join(', ')}`);
}
if (failures.length) {
  console.error(`Failed journeys: ${failures.map(({ name }) => name).join(', ')}`);
  process.exitCode = 1;
}
