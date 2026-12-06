import { SearchInput } from '../shared/search-input';
import React, {
  useEffect,
  useState,
  api,
  useOperationScope,
  isApiRequestError,
  requestErrorMessage,
  getApiIdentity,
} from '@collector/runtime';
import type { components } from '../generated/api';
import { ownAccessLoss, stillManages } from './people-changes';
import { roles, roleLabel, roleHelp, type Role } from '../shared/roles';

// collection-access.js holds the forms of Settings → This collection that
// need curation routes: People (below), General's rename, Storage and the
// email connection. The server serves it only where curation is allowed, so
// app.js, served to every viewer, does not carry them. Owned by chunk S2.
export { RenameCollection } from './collection-general';
export { default as CollectionMaintenance } from './collection-maintenance';
export { default as CollectionStorage } from './collection-storage';
export { default as MailConnection } from './mail-connection';

type Collection = components['schemas']['PresentedCollection'];
type Grant = components['schemas']['GrantView'];
type GrantPage = components['schemas']['Page_GrantView'];
type Feedback = { kind: 'success' | 'error'; text: string };

type Outcome = { page?: GrantPage; own: boolean; done: string } | undefined;

// Who has access to one collection, with their role: Settings → This
// collection → People. Changing a role saves at once. Changing or removing
// your own access first says what you would lose; afterwards the list is not
// read again (you may no longer be allowed to) and `onChanged` reads the
// collection's permissions again, so the page and sidebar follow.
export default function CollectionAccess({
  collection,
  onChanged,
  onSessionExpired,
}: {
  collection: Collection;
  onChanged: () => void;
  onSessionExpired: () => void;
}) {
  const collectionId = collection.id;
  const me = getApiIdentity()?.user_id;
  const [grants, setGrants] = useState<Grant[]>([]);
  const [loadedScope, setLoadedScope] = useState('');
  const [search, setSearch] = useState('');
  const [cursor, setCursor] = useState<string | null>(null);
  const [username, setUsername] = useState('');
  const [role, setRole] = useState<Role>('viewer');
  const [feedback, setFeedback] = useState<Feedback>();
  const [busy, setBusy] = useState(false);
  const [loading, setLoading] = useState(false);
  const [left, setLeft] = useState(false);
  const [nameError, setNameError] = useState('');
  const [reread, setReread] = useState(0);
  const scope = JSON.stringify([collectionId, search]);
  const reads = useOperationScope(scope);
  const writes = useOperationScope(collectionId);
  const rowsCurrent = loadedScope === scope;

  function fail(error: unknown, name?: string) {
    if (isApiRequestError(error) && error.code === 'unauthenticated') {
      onSessionExpired();
      return;
    }
    // A name typed into "Give someone access" that no account has: said
    // next to the field, not as a page error.
    if (isApiRequestError(error) && error.code === 'unknown_account' && name) {
      setNameError(`There is no account named “${name}”. Check the spelling.`);
      return;
    }
    const conflict = isApiRequestError(error) && error.code === 'revision_conflict';
    const lastOwner = isApiRequestError(error) && error.code === 'last_owner';
    setFeedback({
      kind: 'error',
      text: conflict
        ? 'Someone else changed this person’s access a moment ago. The list now shows it; choose again if needed.'
        : lastOwner
          ? `${name ?? 'That person'} is the only Owner. A collection needs an Owner: make someone else an Owner first.`
          : requestErrorMessage(error, 'Only a collection owner can change access.'),
    });
    if (conflict) setLoadedScope('');
  }
  const query = `/collections/${collectionId}/grants?limit=50&search=${encodeURIComponent(search)}`;
  function adopt(page: GrantPage) {
    setGrants(page.items);
    setCursor(page.next_cursor ?? null);
    setLoadedScope(scope);
  }
  useEffect(() => {
    if (!collectionId || left || rowsCurrent) return;
    setLoading(true);
    const timer = setTimeout(
      () =>
        void reads.run((attempt) => api<GrantPage>(query, { signal: attempt.signal }), {
          success: adopt,
          failure: fail,
          settled: () => setLoading(false),
        }),
      150,
    );
    return () => {
      clearTimeout(timer);
      reads.cancel();
    };
  }, [scope, left, rowsCurrent, reread]);
  async function more() {
    if (!rowsCurrent || !cursor || loading) return;
    setLoading(true);
    await reads.run(
      (attempt) =>
        api<GrantPage>(`${query}&cursor=${encodeURIComponent(cursor)}`, { signal: attempt.signal }),
      {
        success: (page) => {
          setGrants((previous) => [...previous, ...page.items]);
          setCursor(page.next_cursor ?? null);
        },
        failure: fail,
        settled: () => setLoading(false),
      },
    );
  }
  // Give, change or remove (`next` null) one person's access. A row carries
  // its revision, so a change someone else made meanwhile is a conflict
  // instead of being overwritten. A name typed into "Give someone access"
  // that isn't in the loaded rows is looked up first, so typing your own
  // name still says what you would lose.
  async function change(name: string, next: Role | null) {
    if (!collectionId || !name) return;
    setBusy(true);
    setFeedback(undefined);
    setNameError('');
    reads.cancel();
    const path = `/collections/${collectionId}/grants/${encodeURIComponent(name)}`;
    const listed = grants.find((grant) => grant.username === name);
    await writes.run(
      async (attempt): Promise<Outcome> => {
        const row =
          listed ??
          (await attempt.wait(api<Grant | null>(path, { signal: attempt.signal }))) ??
          undefined;
        const own = !!row && row.user_id === me;
        if (own) {
          const loss = ownAccessLoss(row!.role, next);
          const question = next
            ? `Make yourself ${roleLabel(next)} of “${collection.name}”?`
            : `Remove your own access to “${collection.name}”?`;
          if (loss && !window.confirm(`${question}\n\n${loss}`)) return undefined;
        }
        const done =
          next === null
            ? `${name} no longer has access.`
            : row && row.role !== next
              ? `${name} is now ${roleLabel(next)} instead of ${roleLabel(row.role)}.`
              : `${name} now has access as ${roleLabel(next)}.`;
        if (next === null)
          await attempt.wait(
            api(`${path}?expected_revision=${row!.revision}`, {
              method: 'DELETE',
              signal: attempt.signal,
            }),
          );
        else
          await attempt.wait(
            api(path, {
              method: 'PUT',
              signal: attempt.signal,
              body: JSON.stringify({ expected_revision: row?.revision ?? 0, role: next }),
            }),
          );
        if (own && !stillManages(next)) return { own, done };
        return {
          page: await attempt.wait(api<GrantPage>(query, { signal: attempt.signal })),
          own,
          done,
        };
      },
      {
        success: (outcome) => {
          // Declined at the question: the list read stopped above is read again.
          if (!outcome) {
            setReread((value) => value + 1);
            return;
          }
          if (name === username.trim()) setUsername('');
          setFeedback({ kind: 'success', text: outcome.done });
          if (outcome.page) adopt(outcome.page);
          if (outcome.own) {
            if (!stillManages(next)) setLeft(true);
            onChanged();
          }
        },
        failure: (error) => fail(error, name),
        settled: () => {
          setBusy(false);
          setLoading(false);
        },
      },
    );
  }
  const exact = username.trim();
  if (left)
    return (
      <div className="embedded-panel">
        {feedback && (
          <p role="status" className="notice">
            {feedback.text}
          </p>
        )}
        <p>You no longer manage who has access to “{collection.name}”.</p>
      </div>
    );
  return (
    <div className="embedded-panel">
      <section className="collection-people" data-unsaved={!!username} aria-busy={busy}>
        {collection.content_permissions.message && (
          <p className="notice" role="note">
            {collection.content_permissions.message}
          </p>
        )}
        <ul className="role-help">
          {roles.map((value) => (
            <li key={value.value}>{roleHelp(value.value)}</li>
          ))}
        </ul>
        <section aria-labelledby="people-who">
          <h3 id="people-who">Who has access</h3>
          {(search || cursor) && (
            <label>
              Find a person
              <SearchInput
                disabled={busy}
                value={search}
                onChange={(event) => setSearch(event.target.value)}
                onClear={() => setSearch('')}
              />
            </label>
          )}
          {loading && <p role="status">Loading…</p>}
          {rowsCurrent && !grants.length && !loading && (
            <p className="muted">
              {search ? 'Nobody matches.' : 'Nobody has been given access yet.'}
            </p>
          )}
          {rowsCurrent && grants.length > 0 && (
            <ul className="people-list">
              {grants.map((grant) => {
                const locked = grant.only_owner;
                const mine = grant.user_id === me;
                return (
                  <li key={grant.user_id}>
                    <span className="person">
                      {grant.username}
                      {(mine || locked) && (
                        <small className="muted">
                          {' '}
                          ({[mine && 'you', locked && 'the only Owner'].filter(Boolean).join(', ')})
                        </small>
                      )}
                    </span>
                    <select
                      aria-label={`Role for ${grant.username}`}
                      title={
                        locked
                          ? 'A collection needs an Owner. Make someone else an Owner first.'
                          : undefined
                      }
                      disabled={busy || locked}
                      value={grant.role}
                      onChange={(event) => void change(grant.username, event.target.value as Role)}
                    >
                      {roles.map((value) => (
                        <option key={value.value} value={value.value}>
                          {value.label}
                        </option>
                      ))}
                    </select>
                    <button
                      type="button"
                      disabled={busy || locked}
                      aria-label={`Remove ${grant.username}`}
                      onClick={() => void change(grant.username, null)}
                    >
                      Remove
                    </button>
                  </li>
                );
              })}
            </ul>
          )}
          {rowsCurrent && cursor && (
            <button type="button" disabled={loading || busy} onClick={() => void more()}>
              Show more
            </button>
          )}
        </section>
        <form
          aria-labelledby="people-add"
          onSubmit={(event) => {
            event.preventDefault();
            void change(exact, role);
          }}
        >
          <h3 id="people-add">Give someone access</h3>
          <p className="muted">Someone who already has access gets the role chosen here instead.</p>
          <div className="form-grid">
            <label>
              Username
              <input
                required
                disabled={busy}
                autoComplete="off"
                value={username}
                aria-invalid={nameError ? true : undefined}
                aria-describedby={nameError ? 'people-add-name-error' : undefined}
                onChange={(event) => {
                  setUsername(event.target.value);
                  setNameError('');
                }}
              />
              {nameError && (
                <span id="people-add-name-error" role="alert" className="field-error">
                  {nameError}
                </span>
              )}
            </label>
            <label>
              Role
              <select
                aria-label="Role"
                disabled={busy}
                value={role}
                onChange={(event) => setRole(event.target.value as Role)}
              >
                {roles.map((value) => (
                  <option key={value.value} value={value.value}>
                    {value.label}
                  </option>
                ))}
              </select>
            </label>
          </div>
          <button className="primary" disabled={busy || !exact}>
            Give access
          </button>
        </form>
        {feedback && (
          <p
            role={feedback.kind === 'error' ? 'alert' : 'status'}
            className={`notice ${feedback.kind === 'error' ? 'error' : ''}`}
          >
            {feedback.text}
          </p>
        )}
      </section>
    </div>
  );
}
