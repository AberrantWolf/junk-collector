// Model tests for Settings → Server → Accounts: which changes each account
// offers, which are refused before asking (the last administrator, the
// default account), and the request each change sends.
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import assert from 'node:assert/strict';
const source = fileURLToPath(new URL('../src/', import.meta.url));
const result = await build({
  stdin: {
    contents: `export * from './settings/account-actions';`,
    resolveDir: source,
    loader: 'ts',
  },
  bundle: true,
  write: false,
  format: 'esm',
  platform: 'neutral',
});
const { accountActions, describeAction, lastAdministrator, accountChange, rowsShown } =
  await import(
    'data:text/javascript;base64,' + Buffer.from(result.outputFiles[0].text).toString('base64')
  );

const me = {
  id: 'me',
  username: 'owner',
  display_name: 'Owner',
  enabled: true,
  administrator: true,
};
const member = {
  id: 'sam',
  username: 'sam',
  display_name: 'Sam',
  enabled: true,
  administrator: false,
};
const context = { me: 'me', defaultId: 'me', enabledAdministrators: 1, multiUser: true };

// Every change to an existing account asks first: each has a sentence of
// what happens and a confirm button of its own.
for (const account of [
  me,
  member,
  { ...member, enabled: false },
  { ...member, administrator: true },
])
  for (const action of accountActions(account, context)) {
    const description = describeAction(action, account, context);
    assert.ok(description.title && description.confirm, `${action} names itself`);
    assert.ok(
      description.blocked || description.effects.length,
      `${action} says what happens or why it can't`,
    );
  }

// Your own password is changed under You → Sign-in, never reset here.
assert.ok(!accountActions(me, context).includes('reset-password'));
assert.ok(accountActions(member, context).includes('reset-password'));
// Resetting someone's password says they are signed out everywhere.
assert.ok(
  describeAction('reset-password', member, context).effects.some((line) => /signed out/.test(line)),
);

// The last enabled administrator can be neither disabled nor demoted.
assert.equal(lastAdministrator(me, context), true);
assert.ok(describeAction('remove-administrator', me, context).blocked);
assert.ok(describeAction('disable', me, { ...context, defaultId: 'other' }).blocked);
const two = { ...context, enabledAdministrators: 2 };
assert.equal(lastAdministrator(me, two), false);
assert.equal(describeAction('remove-administrator', me, two).blocked, undefined);
// A disabled administrator is not counted as the one keeping the server managed.
assert.equal(lastAdministrator({ ...me, enabled: false }, context), false);
// Demoting someone who is not an administrator is never offered.
assert.ok(!accountActions(member, context).includes('remove-administrator'));

// The default account cannot be disabled until another is made default.
assert.ok(describeAction('disable', me, two).blocked);
assert.equal(describeAction('disable', member, two).blocked, undefined);
assert.ok(!accountActions(me, context).includes('make-default'));
// A disabled account can be made neither default nor administrator.
const disabled = { ...member, enabled: false };
assert.ok(describeAction('make-default', disabled, context).blocked);
assert.ok(describeAction('make-administrator', disabled, context).blocked);
assert.ok(accountActions(disabled, context).includes('enable'));

// Changing your own account warns that it affects you.
assert.notDeepEqual(
  describeAction('disable', me, { ...two, defaultId: 'other' }).effects,
  describeAction('disable', { ...me, id: 'other-admin' }, { ...two, defaultId: 'x' }).effects,
);

// Requests change only the flag the action names, and carry the revision.
const account = { ...member, revision: 4 };
assert.deepEqual(accountChange('disable', account), {
  expected_revision: 4,
  display_name: 'Sam',
  enabled: false,
  administrator: false,
});
assert.deepEqual(accountChange('make-administrator', account), {
  expected_revision: 4,
  display_name: 'Sam',
  enabled: true,
  administrator: true,
});
assert.deepEqual(accountChange('remove-administrator', { ...account, administrator: true }), {
  expected_revision: 4,
  display_name: 'Sam',
  enabled: true,
  administrator: false,
});
assert.deepEqual(accountChange('enable', { ...account, enabled: false }), {
  expected_revision: 4,
  display_name: 'Sam',
  enabled: true,
  administrator: false,
});
// Reading the same list again keeps the rows (and an open panel's refusal
// and typed password); a different search, or nothing loaded yet, does not.
assert.equal(rowsShown('', ''), true);
assert.equal(rowsShown('sam', 'sam'), true);
assert.equal(rowsShown('sam', 'robin'), false);
assert.equal(rowsShown(undefined, ''), false);
console.log(
  'Account changes ask first, keep one administrator and the default account, and send only what they name.',
);
