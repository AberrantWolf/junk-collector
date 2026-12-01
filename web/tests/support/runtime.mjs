import { spawn as nodeSpawn, spawnSync } from 'node:child_process';
import path from 'node:path';
import { createServer } from 'node:net';
export { spawnSync };
export const root = path.resolve(import.meta.dirname, '../../..');
export const serverBinary =
  process.env.COLLECTOR_SERVER_BINARY || path.join(root, 'target/debug/collector-server');
export const mediaBinary =
  process.env.COLLECTOR_MEDIA_BINARY || path.join(root, 'target/debug/collector-media');
const children = new Set();
const cleanups = new Set();
export async function deadline(promise, label, millis = 10000) {
  let timer;
  try {
    return await Promise.race([
      promise,
      new Promise((_, reject) => {
        timer = setTimeout(() => reject(Error(`${label} timed out after ${millis}ms`)), millis);
      }),
    ]);
  } finally {
    clearTimeout(timer);
  }
}
function signalOwned(child, signal) {
  try {
    if (child.fixtureGroup) process.kill(-child.pid, signal);
    else child.kill(signal);
  } catch (error) {
    if (error.code !== 'ESRCH') throw error;
  }
}
export async function stopProcess(child, millis = child?.fixtureGrace || 5000) {
  if (!child || child.exitCode !== null || child.signalCode !== null) return;
  const ended = new Promise((resolve) => child.once('exit', resolve));
  signalOwned(child, 'SIGTERM');
  try {
    await deadline(ended, 'child shutdown', millis);
  } catch {
    signalOwned(child, 'SIGKILL');
    await deadline(ended, 'child reap', 5000);
  }
}
export function spawn(command, args = [], options = {}) {
  const grouped = process.platform !== 'win32';
  const child = nodeSpawn(command, args, { ...options, detached: grouped });
  child.fixtureGroup = grouped;
  child.fixtureGrace = command === process.execPath ? 15000 : 5000;
  children.add(child);
  child.once('exit', () => {
    children.delete(child);
    if (grouped) signalOwned(child, 'SIGKILL');
  });
  return child;
}
export function onCleanup(callback) {
  cleanups.add(callback);
  return () => cleanups.delete(callback);
}
export async function cleanup() {
  const results = await Promise.allSettled(
    [...cleanups]
      .map((callback) => callback())
      .concat([...children].map((child) => stopProcess(child))),
  );
  const failed = results.find((result) => result.status === 'rejected');
  if (failed) throw failed.reason;
}
export async function fixturePort() {
  const listener = createServer();
  await new Promise((resolve, reject) => {
    listener.once('error', reject);
    listener.listen(0, '127.0.0.1', resolve);
  });
  const value = listener.address().port;
  await new Promise((resolve) => listener.close(resolve));
  return value;
}
// A provider fixture may intentionally hold a response. Stop accepting
// connections first, then close active sockets so they cannot pin teardown.
export async function closeHttpFixture(server, label = 'HTTP fixture') {
  if (!server.listening) return;
  const closed = new Promise((resolve, reject) =>
    server.close((error) => (error ? reject(error) : resolve())),
  );
  server.closeAllConnections();
  await deadline(closed, label + ' shutdown', 5000);
}

// Runs journeys in their own processes, `jobs` at a time. Journeys marked
// `serial` run afterwards, one at a time, because they measure timing or play
// real audio and contention could make them fail. With more than one job, each
// journey's output is held and printed in one piece when it ends, so logs from
// journeys running side by side don't interleave.
export async function runJourneys(journeys, { report = console.log, jobs = 1 } = {}) {
  const failures = [];
  async function run({ name, command, args = [], options = {}, timeout }, buffered) {
    report(`Starting ${name}`);
    const start = Date.now();
    let child,
      output = '';
    try {
      child = spawn(
        command,
        args,
        buffered ? { ...options, stdio: ['ignore', 'pipe', 'pipe'] } : options,
      );
      if (buffered) {
        child.stdout.on('data', (chunk) => (output += chunk));
        child.stderr.on('data', (chunk) => (output += chunk));
      }
      const ended = new Promise((resolve, reject) => {
        child.once('error', reject);
        child.once('exit', (code, signal) =>
          code === 0 ? resolve() : reject(Error(`${name} failed (${signal || code})`)),
        );
      });
      try {
        await deadline(ended, name, timeout);
      } finally {
        if (child.pid) await stopProcess(child);
      }
      if (output) report(output.trimEnd());
      report(`${name}: ${((Date.now() - start) / 1000).toFixed(2)}s`);
    } catch (error) {
      if (output) report(output.trimEnd());
      failures.push({ name, error });
      report(String(error));
    }
  }
  const parallel = journeys.filter((journey) => !journey.serial),
    serial = journeys.filter((journey) => journey.serial);
  const width = Math.max(1, Math.min(jobs, parallel.length));
  let next = 0;
  await Promise.all(
    Array.from({ length: width }, async () => {
      while (next < parallel.length) await run(parallel[next++], width > 1);
    }),
  );
  for (const journey of serial) await run(journey, false);
  // Report failures in the order they were listed, however they finished.
  return failures.sort(
    (a, b) =>
      journeys.findIndex((j) => j.name === a.name) - journeys.findIndex((j) => j.name === b.name),
  );
}

export async function waitForServer(url, child, { timeout = 20000, logs = () => '' } = {}) {
  const until = Date.now() + timeout;
  while (Date.now() < until) {
    if (child && (child.exitCode !== null || child.signalCode !== null))
      throw Error(`Server exited before readiness: ${logs()}`);
    try {
      const response = await fetch(url, { signal: AbortSignal.timeout(1000) });
      if (response.ok) return;
    } catch {}
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw Error(`Server readiness timed out: ${url}\n${logs()}`);
}
let exiting = false;
async function finish(code, error) {
  if (exiting) return;
  exiting = true;
  if (error) console.error(error);
  try {
    await cleanup();
  } catch (failure) {
    console.error(failure);
    code = 1;
  }
  process.exit(code);
}
process.once('SIGINT', () => void finish(130));
process.once('SIGTERM', () => void finish(143));
process.once('uncaughtException', (error) => void finish(1, error));
process.once('unhandledRejection', (error) => void finish(1, error));
// Free loopback ports for one server, all distinct. Every listener stays open
// until all are chosen, so the system can't hand the same port out twice.
export async function fixturePorts(count) {
  const listeners = [];
  try {
    for (let i = 0; i < count; i++) {
      const listener = createServer();
      listeners.push(listener);
      await new Promise((resolve, reject) => {
        listener.once('error', reject);
        listener.listen(0, '127.0.0.1', resolve);
      });
    }
    return listeners.map((listener) => listener.address().port);
  } finally {
    await Promise.all(
      listeners.map((listener) => new Promise((resolve) => listener.close(resolve))),
    );
  }
}
