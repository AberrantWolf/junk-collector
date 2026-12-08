// Model tests for the Add page after Start: what a finished import says, the
// folders that got no FLAC copy, and recording an email receipt on the entry
// an import made, exactly once, with a crash or lost answer at each step.
import assert from 'node:assert/strict';
import test from 'node:test';
import { loadSource } from './support/load-source.mjs';

const model = await loadSource('imports/add-after-import-model', { allow: ['runtime'] });

test('finished summary, FLAC shortfall, and cleanup question', () => {
  // The finished line adds up to what was asked for.
  assert.equal(
    model.finishedLine({
      added_count: 6,
      needs_you_count: 1,
      needs_you_imports_count: 0,
      not_started: 0,
    }),
    'Import finished: 6 added, 1 needs you',
  );
  assert.equal(
    model.finishedLine({
      added_count: 3,
      needs_you_count: 1,
      needs_you_imports_count: 1,
      not_started: 2,
    }),
    'Import finished: 3 added, 2 need you, 2 couldn’t start',
  );
  assert.equal(
    model.finishedLine({
      added_count: 0,
      needs_you_count: 0,
      needs_you_imports_count: 0,
      not_started: 0,
    }),
    'Import finished: 0 added',
  );
  assert.equal(model.someNames(['A']), 'A');
  assert.equal(model.someNames(['A', 'B']), 'A and B');
  assert.equal(model.someNames(['A', 'B', 'C', 'D']), 'A, B, C and D');
  assert.equal(model.someNames(['A', 'B', 'C', 'D', 'E']), 'A, B, C and 2 more');

  // Folders without a FLAC copy are named only when FLAC was asked for, and
  // folders that never started are not counted among them.
  const plan = (title, available, reason = null) => ({
    default_title: title,
    preparation_available: available,
    preparation_reason: reason,
    source: { kind: 'inbox', label: 'Music drop', package_name: title },
  });
  // What each folder's copy came to, never what looked possible before.
  const done = (state) => ({ import: { preparation: state } });
  const folders = [
    { plan: plan('Harbour Lights', true), ...done('succeeded') },
    { plan: plan('Mixed Formats', true), ...done('failed') },
    { plan: plan('Still going', true), ...done('active') },
    { plan: plan('Sampler', false, 'Mixed formats.'), import: {} },
    { plan: plan('Other', false, 'Mixed formats.'), import: {} },
    { plan: plan('Night Songs', false), import: {} },
    { plan: plan('Broken', true), error: 'refused' },
    // Its files turned out to be float WAV: no FLAC, and no failure either.
    {
      plan: plan('Float album', true),
      import: { preparation: 'skipped', preparation_note: 'All float WAV.' },
    },
  ];
  const flac = {
    audio_preparation: { codec: 'flac' },
    analysis: 'automatic',
    prepare_music: false,
  };
  const outcome = model.flacOutcome(flac, folders);
  assert.equal(outcome.made, 1, 'only a copy that exists counts as made');
  assert.deepEqual(outcome.failed, ['Mixed Formats'], 'a failed copy is named as failed');
  assert.deepEqual(
    outcome.names,
    ['Sampler', 'Other', 'Night Songs', 'Float album'],
    'folders that could not get one, known before or after reading their files; one that never started is not counted',
  );
  assert.deepEqual(outcome.reasons, ['Mixed formats.', 'All float WAV.'], 'each reason once');
  assert.ok(
    !outcome.failed.includes('Still going') && !outcome.names.includes('Still going'),
    'a copy still to come is not claimed either way',
  );
  const none = { names: [], reasons: [], failed: [], made: 0 };
  assert.deepEqual(
    model.flacOutcome({ ...flac, audio_preparation: { codec: 'none' } }, folders),
    none,
  );
  assert.deepEqual(model.flacOutcome({ ...flac, analysis: 'preserve_only' }, folders), none);
  assert.equal(
    model.flacOutcome(
      { audio_preparation: null, analysis: 'automatic', prepare_music: true },
      folders,
    ).made,
    1,
    'the older FLAC flag counts too',
  );
  const namedCleanup = model.cleanupQuestion(6, 'Music drop');
  assert.ok(namedCleanup.includes('6') && namedCleanup.includes('Music drop'));
  const unnamedCleanup = model.cleanupQuestion(1, '');
  assert.ok(unnamedCleanup.length > 0 && unnamedCleanup !== namedCleanup);
});

const published = (item) => ({
  import_id: 'i',
  import: { phase: 'published', target_item_id: item },
});

test('receiptTarget chooses an entry only when unambiguous and finished', () => {
  assert.equal(model.receiptTarget({ state: 'draft' }, []).kind, 'wait');
  assert.equal(
    model.receiptTarget({ state: 'accepted' }, [{ import_id: null, import: null }]).kind,
    'wait',
    'not admitted yet',
  );
  assert.equal(
    model.receiptTarget({ state: 'completed' }, [
      published('e1'),
      { import_id: 'j', import: { phase: 'awaiting_review', target_item_id: 'e1' } },
    ]).kind,
    'wait',
    'a folder waiting on a choice holds it',
  );
  assert.deepEqual(
    model.receiptTarget({ state: 'completed' }, [published('e1'), published('e1')]),
    { kind: 'entry', item: 'e1' },
    'grouped discs are one entry',
  );
  assert.deepEqual(
    model.receiptTarget({ state: 'completed' }, [
      published('e1'),
      { error: 'refused', import_id: null },
    ]),
    { kind: 'entry', item: 'e1' },
  );
  assert.equal(
    model.receiptTarget({ state: 'completed' }, [published('e1'), published('e2')]).kind,
    'none',
    'two entries: no guess',
  );
  assert.equal(
    model.receiptTarget({ state: 'cancelled' }, [{ import_id: null, import: null }]).kind,
    'none',
    'a cancelled batch admits nothing more',
  );
  assert.equal(
    model.receiptTarget({ state: 'completed' }, [
      { import_id: 'i', import: { phase: 'cancelled' } },
    ]).kind,
    'none',
  );
});

const receipt = {
  id: 'mail:1',
  title: 'Night Songs',
  store: 'Bandcamp',
  purchase: null,
  revision: 4,
  collection: 'c1',
  order: { id: 'mail:1', title: 'Night Songs', source_keys: ['mail:1'], status: 'purchased' },
};

// A fake server with the real rules that matter: an entry lists the orders
// recorded on it; accepting checks the entry's revision and refuses a receipt
// that is already recorded. `faults` makes one named step fail once.
function server({ members, state = 'completed' }) {
  const items = new Map([
    [
      'e1',
      { id: 'e1', title: 'Night Songs', collection_id: 'c1', revision: 7, purchase_orders: [] },
    ],
    ['e2', { id: 'e2', title: 'Other', collection_id: 'c1', revision: 1, purchase_orders: [] }],
  ]);
  const world = { members, state, items, accepted: 0, faults: new Set(), accepted_on: null };
  const fail = (status, message = 'refused') => Object.assign(new Error(message), { status });
  world.request = async (path, init = {}) => {
    const step = `${init.method || 'GET'} ${path.split('?')[0]}`;
    if (world.faults.has('before:' + step)) {
      world.faults.delete('before:' + step);
      throw new TypeError('network down');
    }
    if (path.startsWith('/intakes/') && path.includes('/members'))
      return { items: world.members, next_cursor: null };
    if (path.startsWith('/intakes/')) return { state: world.state };
    if (path.startsWith('/items/')) return structuredClone(items.get(path.slice(7)));
    if (path.endsWith('/accept')) {
      const body = JSON.parse(init.body);
      const item = items.get(body.item_id);
      if (world.faults.has('bump-revision')) {
        world.faults.delete('bump-revision');
        item.revision++;
      }
      if (
        world.accepted_on ||
        body.suggestion_revision !== 4 ||
        body.expected_revision !== item.revision
      )
        throw fail(409, 'conflict');
      item.purchase_orders.push(body.purchase);
      item.revision++;
      world.accepted++;
      world.accepted_on = item.id;
      if (world.faults.has('after:' + step)) {
        world.faults.delete('after:' + step);
        throw new TypeError('answer lost');
      }
      return structuredClone(item);
    }
    throw new Error('unexpected ' + path);
  };
  return world;
}

const waiting = { intake: 'b1', receipt };

test('settleReceipt records an email receipt exactly once across faults and conflicts', async () => {
  // Waits while the folder is still importing, then records once.
  {
    const world = server({
      members: [{ import_id: 'i', import: { phase: 'analyzing', target_item_id: 'e1' } }],
      state: 'accepted',
    });
    assert.equal((await model.settleReceipt(world.request, waiting)).kind, 'waiting');
    assert.equal(world.accepted, 0, 'nothing is recorded before the entry exists');
    world.members = [published('e1')];
    world.state = 'completed';
    const outcome = await model.settleReceipt(world.request, waiting);
    assert.equal(outcome.kind, 'recorded');
    assert.equal(outcome.item.id, 'e1');
    assert.equal(world.accepted, 1);
    // Run again (the record was not removed before a crash): nothing more sent.
    assert.equal((await model.settleReceipt(world.request, waiting)).kind, 'recorded');
    assert.equal(world.accepted, 1, 'a second run records nothing');
  }
  // The answer to accept is lost after the server recorded it.
  {
    const world = server({ members: [published('e1')] });
    world.faults.add('after:POST /purchase-suggestions/mail%3A1/accept');
    await assert.rejects(
      model.settleReceipt(world.request, waiting),
      /answer lost/,
      'the caller keeps the record and tries again',
    );
    assert.equal((await model.settleReceipt(world.request, waiting)).kind, 'recorded');
    assert.equal(world.accepted, 1, 'recorded exactly once');
  }
  // The connection drops before each step: nothing is recorded, nothing lost.
  for (const step of [
    'GET /intakes/b1',
    'GET /intakes/b1/members',
    'GET /items/e1',
    'POST /purchase-suggestions/mail%3A1/accept',
  ]) {
    const world = server({ members: [published('e1')] });
    world.faults.add('before:' + step);
    await assert.rejects(model.settleReceipt(world.request, waiting), /network down/, step);
    assert.equal(world.accepted, 0, step);
    assert.equal((await model.settleReceipt(world.request, waiting)).kind, 'recorded', step);
    assert.equal(world.accepted, 1, step);
  }
  // The entry changes between reading it and recording (a lookup finished).
  {
    const world = server({ members: [published('e1')] });
    world.faults.add('bump-revision');
    assert.equal((await model.settleReceipt(world.request, waiting)).kind, 'recorded');
    assert.equal(world.accepted, 1);
  }
  // Recorded on another entry from Email receipts meanwhile: not recorded here.
  {
    const world = server({ members: [published('e1')] });
    world.accepted_on = 'e2';
    const outcome = await model.settleReceipt(world.request, waiting);
    assert.equal(outcome.kind, 'not-recorded');
    assert.match(outcome.reason, /Email receipts/);
    assert.equal(world.items.get('e1').purchase_orders.length, 0);
  }
  // An import that made two entries records it on neither.
  {
    const world = server({ members: [published('e1'), published('e2')] });
    assert.equal((await model.settleReceipt(world.request, waiting)).kind, 'not-recorded');
    assert.equal(world.accepted, 0);
  }
});

test('finishStarting hands the receipt to its own record across crashes at every step', async () => {
  const keys = { userId: 'u1', intake: 'b1', receipt, draftKey: 'draft', pendingKey: 'pending' };
  const record = model.receiptKey('u1', 'b1');
  for (let crashAt = 0; crashAt <= 3; crashAt++) {
    const store = new Map([
      ['draft', { receipt }],
      ['pending', { id: 'b1', receipt }],
    ]);
    let writes = 0;
    const save = async (key, value) => {
      if (writes++ === crashAt) throw new Error('crash');
      if (value === undefined) store.delete(key);
      else store.set(key, value);
    };
    await model.finishStarting(save, keys).catch(() => {});
    const kept = store.has(record) || store.get('pending')?.receipt;
    assert.ok(kept, `receipt lost after a crash at step ${crashAt}`);
    assert.ok(
      !(store.has('draft') && !store.has('pending')),
      'a started check never looks unstarted',
    );
    if (store.has('pending'))
      await model.finishStarting(
        async (key, value) => {
          if (value === undefined) store.delete(key);
          else store.set(key, value);
        },
        { ...keys, receipt: store.get('pending').receipt },
      );
    assert.deepEqual([...store.keys()], [record], `after resuming from a crash at step ${crashAt}`);
  }
});
