import { SearchInput } from '../shared/search-input';
import React, {
  useEffect,
  useRef,
  useState,
  api,
  useOperationScope,
  isApiRequestError,
  requestErrorMessage,
} from '@collector/runtime';
import type { components } from '../generated/api';
import { saveGrant } from '../shared/grant-command';
import { CollectionChooser, useCollectionSearch } from '../shared/collection-chooser';
import ActionMenu from '../shared/action-menu';
import {
  accountActions,
  accountChange,
  actionLabel,
  describeAction,
  rowsShown,
  type AccountAction,
  type AccountsContext,
} from './account-actions';
import { planAccess, doneMessage, type AccessIntent, type AccessRow } from './account-access';
import { roles, roleLabel, roleHelp, type Role } from '../shared/roles';

// Settings → Server → Accounts: who can sign in. Owned by chunk S4; ships
// in administration.js. Every change to an existing account asks first and
// says what happens (account-actions.ts).

type Settings = components['schemas']['ServerSettingsView'];
type Account = components['schemas']['AccountView'];
type AccountPage = components['schemas']['Page_AccountView'];
type Collection = components['schemas']['PresentedCollection'];
type Access = components['schemas']['AccountAccess'];
type Feedback = { kind: 'success' | 'error'; text: string };
export type ServerSectionProps = {
  collections: Collection[];
  onSessionExpired: () => void;
  onSection: (section: string) => void;
};

export default function Accounts({ collections, onSessionExpired, onSection }: ServerSectionProps) {
  const [settings, setSettings] = useState<Settings>();
  const [settingsError, setSettingsError] = useState('');
  const [accounts, setAccounts] = useState<Account[]>([]);
  const [search, setSearch] = useState('');
  const [cursor, setCursor] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [listError, setListError] = useState('');
  const [revision, setRevision] = useState(0);
  const [loadedScope, setLoadedScope] = useState('');
  const [listSearch, setListSearch] = useState<string>();
  const [feedback, setFeedback] = useState<Feedback>();
  const [busy, setBusy] = useState(false);
  const [open, setOpen] = useState<{ id: string; action: AccountAction | 'access' }>();
  const scope = JSON.stringify([search, revision]);
  const reads = useOperationScope(scope);
  const current = loadedScope === scope;
  function expired(error: unknown) {
    if (isApiRequestError(error) && error.code === 'unauthenticated') {
      onSessionExpired();
      return true;
    }
    return false;
  }
  function query(next?: string) {
    const params = new URLSearchParams({ search, limit: '50' });
    if (next) params.set('cursor', next);
    return `/admin/users?${params}`;
  }
  async function loadSettings() {
    try {
      setSettings(await api<Settings>('/admin/settings'));
      setSettingsError('');
    } catch (error) {
      if (!expired(error))
        setSettingsError(requestErrorMessage(error, 'This needs a server administrator.'));
    }
  }
  useEffect(() => {
    void loadSettings();
  }, [revision]);
  useEffect(() => {
    setLoadedScope('');
    setLoading(true);
    setListError('');
    const timer = setTimeout(
      () =>
        void reads.run((attempt) => api<AccountPage>(query(), { signal: attempt.signal }), {
          success: (page) => {
            setAccounts(page.items);
            setCursor(page.next_cursor ?? null);
            setLoadedScope(scope);
            setListSearch(search);
          },
          failure: (error) => {
            if (!expired(error)) setListError(requestErrorMessage(error));
          },
          settled: () => setLoading(false),
        }),
      search ? 150 : 0,
    );
    return () => {
      clearTimeout(timer);
      reads.cancel();
    };
  }, [scope]);
  async function more() {
    if (!current || !cursor || loading) return;
    setLoading(true);
    setListError('');
    await reads.run((attempt) => api<AccountPage>(query(cursor), { signal: attempt.signal }), {
      success: (page) => {
        setAccounts((list) => [
          ...list,
          ...page.items.filter((value) => !list.some((previous) => previous.id === value.id)),
        ]);
        setCursor(page.next_cursor ?? null);
      },
      failure: (error) => {
        if (!expired(error)) setListError(requestErrorMessage(error));
      },
      settled: () => setLoading(false),
    });
  }
  const context: AccountsContext | undefined = settings && {
    me: settings.current_user_id,
    defaultId: settings.default_user_id,
    enabledAdministrators: settings.enabled_administrators,
    multiUser: settings.multi_user,
  };
  function changed(text: string) {
    setOpen(undefined);
    setFeedback({ kind: 'success', text });
    setRevision((value) => value + 1);
  }
  return (
    <div className="server-accounts" aria-busy={busy}>
      <p>
        An account is someone who can sign in. What they can see is separate: each collection gives
        people access under This collection → People, and Collection access on an account shows
        every collection that person can reach. Administrators manage accounts and the server, and
        still need access to a collection to see its entries.
      </p>
      {settingsError && (
        <p role="alert" className="notice error">
          {settingsError}{' '}
          <button type="button" onClick={() => setRevision((value) => value + 1)}>
            Retry
          </button>
        </p>
      )}
      {settings && !settings.multi_user && (
        <p className="notice">
          This server runs as a single user: the sign-in form signs in as the default account
          without asking for a username, and no accounts can be added. Switching to several accounts
          is a server file setting (<code>multi_user</code>) and needs a restart.{' '}
          <button type="button" className="link-button" onClick={() => onSection('server-file')}>
            Server file settings
          </button>
        </p>
      )}
      {settings?.multi_user && (
        <CreateAccount
          onSessionExpired={onSessionExpired}
          onCreated={(account, text) => {
            setSearch('');
            setFeedback({ kind: 'success', text });
            setRevision((value) => value + 1);
            setOpen({ id: account.id, action: 'access' });
            setAccounts((list) =>
              list.some((value) => value.id === account.id) ? list : [account, ...list],
            );
          }}
          busy={busy}
          setBusy={setBusy}
        />
      )}
      <h3>Accounts</h3>
      <label>
        Find an account
        <SearchInput
          value={search}
          onChange={(event) => setSearch(event.target.value)}
          onClear={() => setSearch('')}
          placeholder="Username or display name"
        />
      </label>
      {feedback && (
        <p
          role={feedback.kind === 'error' ? 'alert' : 'status'}
          className={`notice ${feedback.kind === 'error' ? 'error' : ''}`}
        >
          {feedback.text}
        </p>
      )}
      {loading && <p role="status">Loading accounts…</p>}
      {listError && (
        <p role="alert" className="notice error">
          {listError}{' '}
          <button type="button" onClick={() => setRevision((value) => value + 1)}>
            Retry accounts
          </button>
        </p>
      )}
      {current && !loading && !listError && accounts.length === 0 && <p>No matching accounts.</p>}
      {rowsShown(listSearch, search) && context && (
        <ul className="account-list" aria-busy={loading}>
          {accounts.map((account) => (
            <AccountRow
              key={account.id}
              account={account}
              context={context}
              open={open?.id === account.id ? open.action : undefined}
              onOpen={(action) => {
                setFeedback(undefined);
                setOpen(action ? { id: account.id, action } : undefined);
              }}
              collections={collections}
              busy={busy}
              setBusy={setBusy}
              onSessionExpired={onSessionExpired}
              onStale={() => setRevision((value) => value + 1)}
              onDone={changed}
            />
          ))}
        </ul>
      )}
      {current && cursor && (
        <button type="button" disabled={loading || busy} onClick={() => void more()}>
          More accounts
        </button>
      )}
    </div>
  );
}

function CreateAccount({
  onSessionExpired,
  onCreated,
  busy,
  setBusy,
}: {
  onSessionExpired: () => void;
  onCreated: (account: Account, text: string) => void;
  busy: boolean;
  setBusy: (busy: boolean) => void;
}) {
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [administrator, setAdministrator] = useState(false);
  const [error, setError] = useState('');
  const request = useRef<{ body: string; key: string } | undefined>(undefined);
  async function create() {
    setBusy(true);
    setError('');
    const exact = username.trim();
    const body = JSON.stringify({ username: exact, password, administrator });
    if (request.current?.body !== body) request.current = { body, key: crypto.randomUUID() };
    try {
      const created = await api<{ user_id: string }>('/admin/users', {
        method: 'POST',
        headers: { 'Idempotency-Key': request.current.key },
        body,
      });
      request.current = undefined;
      setUsername('');
      setPassword('');
      setAdministrator(false);
      onCreated(
        {
          id: created.user_id,
          username: exact,
          display_name: exact,
          administrator,
          enabled: true,
          revision: 1,
        },
        `Account ${exact} created. It has no collection access yet.`,
      );
    } catch (error) {
      if (isApiRequestError(error) && error.code === 'unauthenticated') onSessionExpired();
      else setError(requestErrorMessage(error, 'This needs a server administrator.'));
    } finally {
      setBusy(false);
    }
  }
  return (
    <form
      className="account-create"
      data-unsaved={!!username || !!password || administrator}
      onSubmit={(event) => {
        event.preventDefault();
        void create();
      }}
    >
      <h3>Add an account</h3>
      <div className="form-grid">
        <label>
          Username
          <input
            required
            autoComplete="off"
            value={username}
            onChange={(event) => setUsername(event.target.value)}
          />
        </label>
        <label>
          Initial password
          <input
            required
            type="password"
            autoComplete="new-password"
            minLength={12}
            value={password}
            onChange={(event) => setPassword(event.target.value)}
          />
        </label>
      </div>
      <p className="muted">
        The password needs at least 12 characters. Tell the person yourself, and ask them to change
        it under You → Sign-in.
      </p>
      <label className="inline-check">
        <input
          type="checkbox"
          checked={administrator}
          onChange={(event) => setAdministrator(event.target.checked)}
        />{' '}
        Server administrator (manages accounts and the server)
      </label>
      {error && (
        <p role="alert" className="notice error">
          {error}
        </p>
      )}
      <button className="primary" disabled={busy}>
        Create account
      </button>
    </form>
  );
}

function AccountRow({
  account,
  context,
  open,
  onOpen,
  collections,
  busy,
  setBusy,
  onSessionExpired,
  onStale,
  onDone,
}: {
  account: Account;
  context: AccountsContext;
  open?: AccountAction | 'access';
  onOpen: (action?: AccountAction | 'access') => void;
  collections: Collection[];
  busy: boolean;
  setBusy: (busy: boolean) => void;
  onSessionExpired: () => void;
  onStale: () => void;
  onDone: (text: string) => void;
}) {
  // Closing a panel puts focus back on the row, not at the top of the page.
  const actions = useRef<HTMLDivElement>(null);
  const close = () => {
    onOpen(undefined);
    requestAnimationFrame(() =>
      actions.current?.querySelector<HTMLButtonElement>('button:not(:disabled)')?.focus(),
    );
  };
  const tags = [
    account.id === context.me && 'You',
    account.administrator && 'Administrator',
    !account.enabled && 'Disabled',
    account.id === context.defaultId && 'Default account',
  ].filter(Boolean) as string[];
  return (
    <li className="account-row">
      <div className="account-text">
        <strong>{account.display_name}</strong>
        <small>
          {account.username}
          {tags.length ? ' · ' : ''}
          {tags.join(' · ')}
        </small>
      </div>
      <div className="row-actions" ref={actions}>
        <button
          type="button"
          disabled={busy}
          aria-expanded={open === 'access'}
          onClick={() => onOpen(open === 'access' ? undefined : 'access')}
        >
          Collection access
        </button>
        <ActionMenu label={`Change ${account.username}`}>
          {accountActions(account, context).map((action) => (
            <button key={action} type="button" disabled={busy} onClick={() => onOpen(action)}>
              {actionLabel(action)}
            </button>
          ))}
        </ActionMenu>
      </div>
      {open === 'access' && (
        <CollectionAccess
          account={account}
          self={account.id === context.me}
          collections={collections}
          busy={busy}
          setBusy={setBusy}
          onSessionExpired={onSessionExpired}
          onClose={close}
        />
      )}
      {open && open !== 'access' && (
        <ConfirmAction
          action={open}
          account={account}
          context={context}
          busy={busy}
          setBusy={setBusy}
          onSessionExpired={onSessionExpired}
          onStale={onStale}
          onCancel={close}
          onDone={onDone}
        />
      )}
    </li>
  );
}

// Plain sentences for the server's refusals, naming the account.
function refusal(error: unknown, who: string) {
  if (isApiRequestError(error))
    switch (error.code) {
      case 'last_administrator':
        return `${who} is the only enabled administrator. Make another account an administrator first.`;
      case 'last_owner':
        return `${who} is the only Owner of a collection. Give that collection another Owner first, under This collection → People.`;
      case 'default_reassignment_required':
        return `${who} is the default account. Make another account the default first.`;
      case 'revision_conflict':
        return `${who} was changed by someone else meanwhile. The list has been read again; check it and try again.`;
    }
  return requestErrorMessage(error, 'This needs a server administrator.');
}

function ConfirmAction({
  action,
  account,
  context,
  busy,
  setBusy,
  onSessionExpired,
  onStale,
  onCancel,
  onDone,
}: {
  action: AccountAction;
  account: Account;
  context: AccountsContext;
  busy: boolean;
  setBusy: (busy: boolean) => void;
  onSessionExpired: () => void;
  onStale: () => void;
  onCancel: () => void;
  onDone: (text: string) => void;
}) {
  const description = describeAction(action, account, context);
  const [password, setPassword] = useState('');
  const [confirmation, setConfirmation] = useState('');
  const [error, setError] = useState('');
  const heading = useRef<HTMLHeadingElement>(null);
  const request = useRef<{ body: string; key: string } | undefined>(undefined);
  useEffect(() => {
    heading.current?.focus();
  }, [action]);
  const passwordProblem =
    action === 'reset-password' &&
    (password.length < 12
      ? 'At least 12 characters.'
      : password !== confirmation
        ? 'The passwords do not match.'
        : '');
  async function submit() {
    setBusy(true);
    setError('');
    const [path, method, body] =
      action === 'reset-password'
        ? [
            `/admin/users/${account.id}/password`,
            'PUT',
            JSON.stringify({ expected_revision: account.revision, password }),
          ]
        : action === 'make-default'
          ? [`/admin/default-user/${account.id}`, 'PUT', undefined]
          : [`/admin/users/${account.id}`, 'PUT', JSON.stringify(accountChange(action, account))];
    if (request.current?.body !== `${path}${body}`)
      request.current = { body: `${path}${body}`, key: crypto.randomUUID() };
    try {
      await api(path, {
        method,
        headers: { 'Idempotency-Key': request.current.key },
        ...(body ? { body } : {}),
      });
      request.current = undefined;
      const self = account.id === context.me;
      // Your own account: the page has to start again without what you lost.
      if (self && action === 'remove-administrator') {
        window.location.assign('/settings');
        return;
      }
      if (self && action === 'disable') {
        window.location.assign('/');
        return;
      }
      onDone(
        {
          'reset-password': `New password set for ${account.username}. They have been signed out everywhere.`,
          disable: `${account.username} is disabled and signed out everywhere.`,
          enable: `${account.username} can sign in again.`,
          'make-administrator': `${account.username} is now an administrator.`,
          'remove-administrator': `${account.username} is no longer an administrator.`,
          'make-default': `${account.username} is now the default account.`,
        }[action],
      );
    } catch (caught) {
      if (isApiRequestError(caught) && caught.code === 'unauthenticated') {
        onSessionExpired();
        return;
      }
      setError(refusal(caught, account.username));
      if (isApiRequestError(caught) && caught.code === 'revision_conflict') onStale();
    } finally {
      setBusy(false);
    }
  }
  return (
    <form
      className={`account-confirm ${description.danger ? 'account-confirm-danger' : ''}`}
      aria-labelledby={`confirm-${account.id}`}
      data-unsaved={!!password || !!confirmation}
      onSubmit={(event) => {
        event.preventDefault();
        if (!description.blocked && !passwordProblem) void submit();
      }}
    >
      <h4 id={`confirm-${account.id}`} ref={heading} tabIndex={-1}>
        {description.title}
      </h4>
      {description.blocked ? (
        <p className="notice" role="note">
          {description.blocked}
        </p>
      ) : (
        <ul>
          {description.effects.map((line) => (
            <li key={line}>{line}</li>
          ))}
        </ul>
      )}
      {action === 'reset-password' && !description.blocked && (
        <div className="form-grid">
          <label>
            New password
            <input
              required
              type="password"
              autoComplete="new-password"
              minLength={12}
              value={password}
              onChange={(event) => setPassword(event.target.value)}
            />
          </label>
          <label>
            Confirm new password
            <input
              required
              type="password"
              autoComplete="new-password"
              value={confirmation}
              onChange={(event) => setConfirmation(event.target.value)}
            />
          </label>
        </div>
      )}
      {action === 'reset-password' && (password || confirmation) && passwordProblem && (
        <p className="muted">{passwordProblem}</p>
      )}
      {error && (
        <p role="alert" className="notice error">
          {error}
        </p>
      )}
      <div className="row-actions">
        {!description.blocked && (
          <button
            className={description.danger ? 'danger' : 'primary'}
            disabled={busy || !!passwordProblem}
          >
            {busy ? 'Working…' : description.confirm}
          </button>
        )}
        <button type="button" disabled={busy} onClick={onCancel}>
          {description.blocked ? 'Close' : 'Cancel'}
        </button>
      </div>
    </form>
  );
}

// One person's role in every collection, with a way to change or remove
// each and to remove them from all at once, then a form to give access to
// another collection. Every change asks first, naming the person and the
// collections (account-access.ts). Giving new access still needs an Owner
// of that collection; changing or removing existing access does not.
function CollectionAccess({
  account,
  self,
  collections,
  busy,
  setBusy,
  onSessionExpired,
  onClose,
}: {
  account: Account;
  self: boolean;
  collections: Collection[];
  busy: boolean;
  setBusy: (busy: boolean) => void;
  onSessionExpired: () => void;
  onClose: () => void;
}) {
  const who =
    account.display_name && account.display_name !== account.username
      ? `${account.display_name} (${account.username})`
      : account.username;
  const [rows, setRows] = useState<AccessRow[]>();
  const [loadError, setLoadError] = useState('');
  const [reload, setReload] = useState(0);
  const [intent, setIntent] = useState<AccessIntent>();
  const [error, setError] = useState('');
  const [done, setDone] = useState('');
  const reads = useOperationScope(JSON.stringify([account.id, reload]));
  const request = useRef<{ body: string; key: string } | undefined>(undefined);
  const heading = useRef<HTMLHeadingElement>(null);
  function adopt(access: Access) {
    setRows(access.collections as AccessRow[]);
  }
  useEffect(() => {
    setLoadError('');
    void reads.run(
      (attempt) => api<Access>(`/admin/users/${account.id}/access`, { signal: attempt.signal }),
      {
        success: adopt,
        failure: (caught) => {
          if (isApiRequestError(caught) && caught.code === 'unauthenticated') onSessionExpired();
          else setLoadError(requestErrorMessage(caught, 'This needs a server administrator.'));
        },
      },
    );
    return () => reads.cancel();
  }, [account.id, reload]);
  useEffect(() => {
    if (intent) heading.current?.focus();
  }, [intent]);
  const plan = intent && rows ? planAccess(intent, rows, who, self) : undefined;
  function ask(next: AccessIntent) {
    setError('');
    setDone('');
    setIntent(next);
  }
  async function confirm() {
    if (!plan || plan.blocked || !rows) return;
    const body = JSON.stringify({ changes: plan.changes });
    if (request.current?.body !== body) request.current = { body, key: crypto.randomUUID() };
    setBusy(true);
    setError('');
    try {
      const access = await api<Access>(`/admin/users/${account.id}/access`, {
        method: 'PUT',
        headers: { 'Idempotency-Key': request.current.key },
        body,
      });
      request.current = undefined;
      // Your own access changed: the sidebar's collections must be read again.
      if (self) {
        window.location.assign('/settings');
        return;
      }
      setDone(doneMessage(plan, rows, account.username));
      setIntent(undefined);
      adopt(access);
    } catch (caught) {
      if (isApiRequestError(caught) && caught.code === 'unauthenticated') {
        onSessionExpired();
        return;
      }
      const code = isApiRequestError(caught) ? caught.code : '';
      setError(
        code === 'last_owner'
          ? `${who} became the only Owner of one of these collections meanwhile. Nothing was changed. The list has been read again.`
          : code === 'revision_conflict'
            ? `Someone changed ${who}’s access meanwhile. Nothing was changed. The list has been read again; check it and choose again.`
            : code === 'not_found'
              ? `One of these collections isn’t there any more; it may have been deleted. Nothing was changed. The list has been read again.`
              : `${requestErrorMessage(caught, 'This needs a server administrator.')} Nothing was changed.`,
      );
      if (code === 'last_owner' || code === 'revision_conflict' || code === 'not_found') {
        request.current = undefined;
        setIntent(undefined);
        setReload((value) => value + 1);
      }
    } finally {
      setBusy(false);
    }
  }
  return (
    <section className="account-confirm" aria-label="Account collection access">
      <h4>{self ? 'Your collection access' : `${who}’s collection access`}</h4>
      {loadError && (
        <p role="alert" className="notice error">
          {loadError}{' '}
          <button type="button" onClick={() => setReload((value) => value + 1)}>
            Retry
          </button>
        </p>
      )}
      {!rows && !loadError && <p role="status">Loading…</p>}
      {rows && !rows.length && (
        <p className="muted">
          {self ? 'You have' : `${account.username} has`} no access to any collection.
        </p>
      )}
      {rows && rows.length > 0 && (
        <ul className="people-list account-access-list">
          {rows.map((row) => (
            <li key={row.collection_id}>
              <span className="person">
                {row.name}
                {row.only_owner && <small className="muted"> (the only Owner)</small>}
              </span>
              <select
                aria-label={`Role in ${row.name}`}
                title={
                  row.only_owner
                    ? 'A collection needs an Owner. Give it another Owner first.'
                    : !account.enabled
                      ? 'Enable the account to change its roles. Its access can still be removed.'
                      : undefined
                }
                disabled={busy || row.only_owner || !account.enabled}
                value={
                  intent?.kind === 'role' && intent.collection === row.collection_id
                    ? intent.role
                    : row.role
                }
                onChange={(event) =>
                  ask({
                    kind: 'role',
                    collection: row.collection_id,
                    role: event.target.value as AccessRow['role'],
                  })
                }
              >
                {roles.map((value) => (
                  <option key={value.value} value={value.value}>
                    {value.label}
                  </option>
                ))}
              </select>
              <button
                type="button"
                disabled={busy || row.only_owner}
                aria-label={`Remove from ${row.name}`}
                onClick={() => ask({ kind: 'remove', collection: row.collection_id })}
              >
                Remove
              </button>
            </li>
          ))}
        </ul>
      )}
      {rows && rows.length > 1 && (
        <div className="row-actions">
          <button
            type="button"
            className="danger"
            disabled={busy}
            onClick={() => ask({ kind: 'remove-all' })}
          >
            Remove from all collections…
          </button>
        </div>
      )}
      {done && <p role="status">{done}</p>}
      {plan && (
        <form
          className={`account-confirm ${plan.danger ? 'account-confirm-danger' : ''}`}
          aria-labelledby={`access-${account.id}`}
          onSubmit={(event) => {
            event.preventDefault();
            void confirm();
          }}
        >
          <h5 id={`access-${account.id}`} ref={heading} tabIndex={-1}>
            {plan.title}
          </h5>
          {plan.blocked ? (
            <p className="notice" role="note">
              {plan.blocked}
            </p>
          ) : (
            <ul>
              {plan.effects.map((line) => (
                <li key={line}>{line}</li>
              ))}
            </ul>
          )}
          <div className="row-actions">
            {!plan.blocked && (
              <button className={plan.danger ? 'danger' : 'primary'} disabled={busy}>
                {busy ? 'Working…' : plan.confirm}
              </button>
            )}
            <button
              type="button"
              disabled={busy}
              onClick={() => {
                setIntent(undefined);
                setError('');
              }}
            >
              {plan.blocked ? 'Close' : 'Cancel'}
            </button>
          </div>
        </form>
      )}
      {error && (
        <p role="alert" className="notice error">
          {error}
        </p>
      )}
      <GiveAccess
        account={account}
        collections={collections}
        busy={busy}
        setBusy={setBusy}
        onSessionExpired={onSessionExpired}
        onGiven={() => setReload((value) => value + 1)}
      />
      <div className="row-actions">
        <button type="button" disabled={busy} onClick={onClose}>
          Done
        </button>
      </div>
    </section>
  );
}

function GiveAccess({
  account,
  collections,
  busy,
  setBusy,
  onSessionExpired,
  onGiven,
}: {
  account: Account;
  collections: Collection[];
  busy: boolean;
  setBusy: (busy: boolean) => void;
  onSessionExpired: () => void;
  onGiven: () => void;
}) {
  const [collection, setCollection] = useState('');
  const [role, setRole] = useState<Role>('viewer');
  const [saved, setSaved] = useState('');
  const [error, setError] = useState('');
  const choices = useCollectionSearch(
    collection,
    { minRole: 2 },
    collections.find(
      (value) => value.id === collection && value.effective_permissions.can_manage_access,
    ),
    onSessionExpired,
  );
  const writes = useOperationScope(JSON.stringify([account.id, collection]));
  async function give() {
    if (!collection) return;
    setBusy(true);
    setError('');
    setSaved('');
    const name = choices.selected?.name ?? 'the collection';
    await writes.run((attempt) => saveGrant(attempt, collection, account.username, role), {
      success: () => {
        setSaved(`${account.username} is now ${roleLabel(role)} of ${name}.`);
        onGiven();
      },
      failure: (caught) => {
        if (isApiRequestError(caught) && caught.code === 'unauthenticated') onSessionExpired();
        else
          setError(
            requestErrorMessage(caught, 'Only an Owner of that collection can give access to it.'),
          );
      },
      settled: () => setBusy(false),
    });
  }
  if (!account.enabled)
    return (
      <p className="muted">
        {account.username} is disabled, so they can’t be given access to another collection until
        the account is enabled.
      </p>
    );
  return (
    <div className="account-give">
      <h5>Give access to a collection</h5>
      <p className="muted">
        You can give access to collections you are an Owner of. This replaces any role they already
        have there.
      </p>
      <CollectionChooser
        label="Collection"
        value={collection}
        onChange={(value) => {
          setCollection(value);
          setSaved('');
        }}
        choices={choices}
        disabled={busy}
      />
      <label>
        Role
        <select
          aria-label="Role"
          value={role}
          onChange={(event) => {
            setRole(event.target.value as Role);
            setSaved('');
          }}
          disabled={busy}
        >
          {roles.map((value) => (
            <option key={value.value} value={value.value}>
              {value.label}
            </option>
          ))}
        </select>
      </label>
      <p className="muted">{roleHelp(role)}</p>
      {saved && <p role="status">{saved}</p>}
      {error && (
        <p role="alert" className="notice error">
          {error}
        </p>
      )}
      <div className="row-actions">
        <button
          type="button"
          className="primary"
          disabled={busy || !collection}
          onClick={() => void give()}
        >
          Give access
        </button>
      </div>
    </div>
  );
}
