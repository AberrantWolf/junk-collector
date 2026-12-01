// Settings → Server → Accounts: which changes each account offers, what
// each one does, and when one cannot be made. Every change asks first with
// these sentences. The server enforces the same limits; these only explain
// them before anyone presses a button. Owned by chunk S4.

export type AccountFacts = {
  id: string;
  username: string;
  display_name: string;
  enabled: boolean;
  administrator: boolean;
};
export type AccountsContext = {
  // The person using the page.
  me: string;
  defaultId: string;
  // Enabled accounts that are server administrators, from /admin/settings.
  enabledAdministrators: number;
  multiUser: boolean;
};
export type AccountAction =
  | 'reset-password'
  | 'disable'
  | 'enable'
  | 'make-administrator'
  | 'remove-administrator'
  | 'make-default';
export type ActionDescription = {
  title: string;
  // What happens, one sentence per line.
  effects: string[];
  // Why it cannot be done now; when set, there is nothing to confirm.
  blocked?: string;
  confirm: string;
  // Changes that take something away get the warning colour.
  danger: boolean;
};

function name(account: AccountFacts) {
  return account.display_name && account.display_name !== account.username
    ? `${account.display_name} (${account.username})`
    : account.username;
}

// The only enabled administrator: disabling or demoting them would leave
// nobody who can manage the server.
export function lastAdministrator(account: AccountFacts, context: AccountsContext) {
  return account.enabled && account.administrator && context.enabledAdministrators <= 1;
}

// The changes offered for an account, in the order they are shown. Your own
// password is changed under You → Sign-in, which keeps you signed in.
export function accountActions(account: AccountFacts, context: AccountsContext): AccountAction[] {
  const actions: AccountAction[] = [];
  if (account.id !== context.me) actions.push('reset-password');
  actions.push(account.administrator ? 'remove-administrator' : 'make-administrator');
  actions.push(account.enabled ? 'disable' : 'enable');
  if (account.id !== context.defaultId) actions.push('make-default');
  return actions;
}

export function actionLabel(action: AccountAction) {
  return {
    'reset-password': 'Reset password…',
    disable: 'Disable…',
    enable: 'Enable…',
    'make-administrator': 'Make administrator…',
    'remove-administrator': 'Remove administrator…',
    'make-default': 'Make default account…',
  }[action];
}

export function describeAction(
  action: AccountAction,
  account: AccountFacts,
  context: AccountsContext,
): ActionDescription {
  const who = name(account);
  const self = account.id === context.me;
  switch (action) {
    case 'reset-password':
      return {
        title: `Reset the password for ${who}`,
        danger: true,
        confirm: 'Set new password',
        effects: [
          `${who}’s old password stops working, and they are signed out of every browser and app.`,
          'Their passkeys and recovery codes keep working.',
          'The new password is not sent anywhere. Tell them yourself, and ask them to change it under You → Sign-in.',
        ],
      };
    case 'disable': {
      const blocked =
        account.id === context.defaultId
          ? `${who} is the default account. Make another account the default first.`
          : lastAdministrator(account, context)
            ? `${who} is the only enabled administrator. Make another account an administrator first, or nobody could manage this server.`
            : undefined;
      return {
        title: self ? 'Disable your own account' : `Disable ${who}`,
        danger: true,
        confirm: 'Disable account',
        blocked,
        effects: [
          self
            ? 'You can no longer sign in, and you are signed out right away.'
            : `${who} can no longer sign in, and is signed out of every browser and app.`,
          'Their recovery codes stop working. Passkeys stay registered but cannot sign in while the account is disabled.',
          'Their collection access, lists and imports are kept. You can enable the account again later.',
        ],
      };
    }
    case 'enable':
      return {
        title: `Enable ${who}`,
        danger: false,
        confirm: 'Enable account',
        effects: [
          `${who} can sign in again with their password or a passkey, and sees the collections they have access to.`,
          'Apps they used before need to be connected again, and they should make new recovery codes.',
        ],
      };
    case 'make-administrator':
      return {
        title: `Make ${who} an administrator`,
        danger: false,
        confirm: 'Make administrator',
        blocked: account.enabled ? undefined : `${who} is disabled. Enable the account first.`,
        effects: [
          `${who} can manage accounts and server settings, rename or delete any collection, and change or remove anyone’s existing collection access.`,
          'To see a collection’s entries, or to give people access to it, they still need a role on it (Owner to give access), set under This collection → People.',
        ],
      };
    case 'remove-administrator':
      return {
        title: self ? 'Stop being an administrator' : `Remove administrator from ${who}`,
        danger: true,
        confirm: 'Remove administrator',
        blocked: lastAdministrator(account, context)
          ? `${who} is the only enabled administrator. Make another account an administrator first, or nobody could manage this server.`
          : undefined,
        effects: [
          self
            ? 'You can no longer manage accounts or server settings. The page reloads without the Server settings.'
            : `${who} can no longer manage accounts or server settings.`,
          'Their collection access is kept.',
        ],
      };
    case 'make-default':
      return {
        title: `Make ${who} the default account`,
        danger: false,
        confirm: 'Make default account',
        blocked: account.enabled ? undefined : `${who} is disabled. Enable the account first.`,
        effects: context.multiUser
          ? [
              'Nothing changes at sign-in while the server asks for a username.',
              `If the server is switched to single-user mode, the sign-in form signs in as ${who} without asking for a username.`,
              'The default account cannot be disabled.',
            ]
          : [
              `The sign-in form will sign in as ${who} without asking for a username.`,
              'The default account cannot be disabled.',
            ],
      };
  }
}

// The request body for a change made through PUT /admin/users/{id}.
export function accountChange(
  action: 'disable' | 'enable' | 'make-administrator' | 'remove-administrator',
  account: AccountFacts & { revision: number },
) {
  return {
    expected_revision: account.revision,
    display_name: account.display_name,
    enabled: action === 'enable' ? true : action === 'disable' ? false : account.enabled,
    administrator:
      action === 'make-administrator'
        ? true
        : action === 'remove-administrator'
          ? false
          : account.administrator,
  };
}

// Whether the rows on screen still belong to what is searched for. Reading
// the same search again (after a change, or a conflict) keeps the rows, and
// with them any open panel, its explanation and the typed password; a new
// search replaces them.
export function rowsShown(listSearch: string | undefined, search: string) {
  return listSearch !== undefined && listSearch === search;
}
