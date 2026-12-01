import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadSource } from './support/load-source.mjs';
const deferred = () => {
  let resolve, reject;
  const promise = new Promise((yes, no) => {
    resolve = yes;
    reject = no;
  });
  return { promise, resolve, reject };
};
const alice = { user_id: 'alice', device_id: 'old' };

test('an operation scope drops stale, detached and disposed callbacks', async () => {
  const { OperationScope } = await loadSource('shared/operation-scope');
  const scope = new OperationScope('A');
  const old = deferred();
  const callbacks = [];
  const first = scope.run(() => old.promise, {
    success: () => callbacks.push('old success'),
    failure: () => callbacks.push('old error'),
    settled: () => callbacks.push('old cleanup'),
  });
  scope.bind('B');
  scope.bind('A');
  await scope.run(async () => 42, {
    success: (value) => callbacks.push(value),
    settled: () => callbacks.push('new cleanup'),
  });
  old.reject(new Error('late failure'));
  await first;
  assert.deepEqual(callbacks, [42, 'new cleanup']);
  const ignoredAbort = deferred();
  const detached = scope.run(() => ignoredAbort.promise, {
    success: () => callbacks.push('detached'),
  });
  scope.cancel();
  ignoredAbort.resolve(1);
  await detached;
  assert.equal(callbacks.includes('detached'), false);
  scope.dispose();
  const disposedCallbacks = [];
  await scope.run(
    async () => {
      disposedCallbacks.push(0);
      return 1;
    },
    { success: () => disposedCallbacks.push(1) },
  );
  assert.deepEqual(disposedCallbacks, []);
  const sibling = new OperationScope('A');
  const alive = sibling.begin();
  scope.cancel();
  assert.equal(alive.current(), true);
});

test('authentication waiters share one prompt and cancel independently', async () => {
  const { AuthenticationCoordinator } = await loadSource('shared/authentication-coordinator');
  const prompts = [];
  const coordinator = new AuthenticationCoordinator((request) => {
    const gate = deferred();
    prompts.push({ request, gate });
    return gate.promise;
  });
  const a = new AbortController(),
    b = new AbortController();
  const cancelled = coordinator.wait(alice, a.signal);
  const cancelledCheck = assert.rejects(cancelled, { name: 'AbortError' });
  const survives = coordinator.wait(alice, b.signal);
  await Promise.resolve();
  assert.equal(prompts.length, 1);
  a.abort();
  await cancelledCheck;
  assert.equal(prompts[0].request.signal.aborted, false);
  prompts[0].gate.resolve({ ...alice, device_id: 'new' });
  assert.equal((await survives).user_id, 'alice');
  const c = new AbortController();
  const abandoned = coordinator.wait(alice, c.signal);
  const abandonedCheck = assert.rejects(abandoned, { name: 'AbortError' });
  await Promise.resolve();
  c.abort();
  await abandonedCheck;
  assert.equal(prompts[1].request.signal.aborted, true);
  const latest = coordinator.wait(alice);
  await Promise.resolve();
  let finished = false;
  latest.then(() => (finished = true));
  prompts[1].gate.resolve(alice);
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(finished, false);
  prompts[2].gate.resolve(alice);
  await latest;
  const wrong = coordinator.wait(alice);
  await Promise.resolve();
  prompts[3].gate.resolve({ user_id: 'bob' });
  await assert.rejects(wrong);
});

test('the runtime retries commands unchanged after recent authentication', async () => {
  // The shared browser runtime emits identity-change events even in this Node test.
  globalThis.window = new EventTarget();
  const runtime = await loadSource('shared/runtime', { allow: ['runtime', 'react'] });
  runtime.setApiIdentity(alice);
  const prompt = deferred(),
    promptStarted = deferred();
  runtime.setRecentAuthenticationHandler(async () => {
    promptStarted.resolve();
    return prompt.promise;
  });
  const calls = [];
  globalThis.fetch = async (url, init) => {
    calls.push({
      url,
      body: init.body,
      key: new Headers(init.headers).get('Idempotency-Key'),
      actor: new Headers(init.headers).get('X-Collector-Actor'),
    });
    if (url === '/api/v1/me') return Response.json({ ...alice, device_id: 'new' });
    if (calls.filter((call) => call.url === url).length === 1)
      return Response.json({ error: { code: 'recent_authentication_required' } }, { status: 403 });
    return Response.json({ saved: true });
  };
  const init = {
    method: 'PUT',
    body: JSON.stringify({ target: 'A', revision: 3 }),
    headers: { 'Idempotency-Key': 'immutable-command' },
  };
  const command = runtime.api('/collections/A/grants/alice', init);
  await promptStarted.promise;
  init.body = JSON.stringify({ target: 'B' });
  init.headers['Idempotency-Key'] = 'wrong-key';
  prompt.resolve({ ...alice, device_id: 'new' });
  await command;
  const writes = calls.filter((call) => call.url.includes('grants'));
  assert.equal(writes.length, 2);
  assert.equal(writes[0].actor, 'alice');
  assert.deepEqual(writes[1], writes[0]);
  runtime.setRecentAuthenticationHandler(async () => ({ ...alice, device_id: 'new' }));
  await assert.rejects(
    runtime.api('/devices/old', { method: 'DELETE', authenticationPolicy: 'review' }),
    (error) => error.code === 'authentication_review_required',
  );
  assert.equal(calls.filter((call) => call.url === '/api/v1/devices/old').length, 1);
  runtime.setRecentAuthenticationHandler(async () => ({ user_id: 'bob' }));
  await assert.rejects(runtime.api('/other-command', { method: 'POST' }));
  assert.equal(calls.filter((call) => call.url === '/api/v1/other-command').length, 1);
  runtime.setRecentAuthenticationHandler();
});

test('only typed transient read contention retries; cancellation and account changes stop it', async () => {
  globalThis.window ??= new EventTarget();
  const runtime = await loadSource('shared/runtime', { allow: ['runtime', 'react'] });
  runtime.setApiIdentity(alice);
  const busy = () =>
    Response.json({ error: { code: 'catalog_busy', message: 'Busy' } }, { status: 503 });
  let readCalls = 0;
  globalThis.fetch = async () => (++readCalls < 3 ? busy() : Response.json({ ready: true }));
  assert.deepEqual(await runtime.api('/items/recover'), { ready: true });
  assert.equal(readCalls, 3);
  readCalls = 0;
  globalThis.fetch = async () => {
    readCalls++;
    return busy();
  };
  await assert.rejects(runtime.api('/items/blocked'), (error) => error.code === 'catalog_busy');
  assert.equal(readCalls, 4);
  readCalls = 0;
  await assert.rejects(
    runtime.api('/items/write', { method: 'PUT', body: '{}' }),
    (error) => error.code === 'catalog_busy',
  );
  assert.equal(readCalls, 1);
  readCalls = 0;
  globalThis.fetch = async () => {
    readCalls++;
    return Response.json({ error: { code: 'unavailable' } }, { status: 503 });
  };
  await assert.rejects(runtime.api('/items/unavailable'));
  assert.equal(readCalls, 1);
  readCalls = 0;
  globalThis.fetch = async () => {
    readCalls++;
    return busy();
  };
  const readAbort = new AbortController();
  const interrupted = runtime.api('/items/cancel', { signal: readAbort.signal });
  const cancelledRead = assert.rejects(interrupted, { name: 'AbortError' });
  setTimeout(() => readAbort.abort(), 10);
  await cancelledRead;
  assert.equal(readCalls, 1);
  readCalls = 0;
  const changedAccount = runtime.api('/items/old-account');
  const changedRead = assert.rejects(changedAccount, /Account changed/);
  setTimeout(() => runtime.setApiIdentity({ user_id: 'bob' }), 10);
  await changedRead;
  assert.equal(readCalls, 1);
  runtime.setApiIdentity(alice);
});
