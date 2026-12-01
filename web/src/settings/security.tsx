import { appearancePreference, setAppearance, type Appearance } from './appearance';
import React, {
  useEffect,
  useState,
  api,
  useOperationScope,
  registerPasskey,
  isApiRequestError,
  requestErrorMessage,
  usePlaybackPreference,
  setPlaybackPreference,
  validOpusBitrate,
  type PlaybackFormat,
} from '@collector/runtime';
import type { components } from '../generated/api';

// Settings → You: one export per section (settings-you.tsx mounts them), and
// the app approval form the /pair page uses too. Served to every listener as
// security.js. Secrets are never shown again once shown, except recovery
// codes in the moment they are made.

type Account = components['schemas']['AccountView'];
type MetadataPreferences = components['schemas']['MetadataPreferences'];
type Session = components['schemas']['SessionView'];
type Passkey = components['schemas']['PasskeyView'];
type NativeDevice = components['schemas']['NativeDeviceView'];
type Features = components['schemas']['FeaturesResponse'];
type Pairing = components['schemas']['Pairing'];
type RecoveryStatus = components['schemas']['RecoveryCodesStatus'];
type Enrollment = components['schemas']['EnrollmentView'];
type Page<T> = { items: T[]; next_cursor: string | null };
type Expired = { onSessionExpired: () => void };

// The shell listens for this to stop asking about recovery codes.
export const recoveryCodesMadeEvent = 'collector-recovery-codes-made';

const day = (value: string) =>
  new Date(value).toLocaleDateString(undefined, {
    year: 'numeric',
    month: 'short',
    day: 'numeric',
  });
const plural = (count: number, one: string, many = `${one}s`) =>
  `${count} ${count === 1 ? one : many}`;
const signedOut = (error: unknown) => isApiRequestError(error) && error.code === 'unauthenticated';

// One message line per section: what just happened, or why it did not.
function useFeedback({ onSessionExpired }: Expired) {
  const [message, setMessage] = useState<{ text: string; error: boolean }>();
  return {
    clear: () => setMessage(undefined),
    say: (text: string) => setMessage({ text, error: false }),
    fail: (error: unknown) => {
      if (signedOut(error)) onSessionExpired();
      else setMessage({ text: requestErrorMessage(error), error: true });
    },
    view: message && (
      <p
        role={message.error ? 'alert' : 'status'}
        className={`notice ${message.error ? 'error' : ''}`}
      >
        {message.text}
      </p>
    ),
  };
}

// A list the server hands out page by page (browsers, apps, passkeys).
function usePagedList<T extends { id: string }>(
  path: string,
  operation: string,
  { onSessionExpired }: Expired,
) {
  const [rows, setRows] = useState<T[]>();
  const [cursor, setCursor] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const scope = useOperationScope(path);
  const failed = (value: unknown) => {
    if (signedOut(value)) onSessionExpired();
    else setError(requestErrorMessage(value));
  };
  async function load() {
    setLoading(true);
    setError('');
    await scope.run(
      (attempt) => api<Page<T>>(`${path}?limit=50`, { signal: attempt.signal, operation }),
      {
        success: (page) => {
          setRows(page.items);
          setCursor(page.next_cursor);
        },
        failure: failed,
        settled: () => setLoading(false),
      },
    );
  }
  async function more() {
    if (!cursor || loading) return;
    setLoading(true);
    setError('');
    await scope.run(
      (attempt) =>
        api<Page<T>>(`${path}?limit=50&cursor=${encodeURIComponent(cursor)}`, {
          signal: attempt.signal,
          operation,
        }),
      {
        success: (page) => {
          setRows((current) => [
            ...(current ?? []),
            ...page.items.filter((item) => !current?.some((previous) => previous.id === item.id)),
          ]);
          setCursor(page.next_cursor);
        },
        failure: failed,
        settled: () => setLoading(false),
      },
    );
  }
  useEffect(() => {
    void load();
  }, []);
  return {
    rows,
    cursor,
    loading,
    error,
    load,
    more,
    cancel: () => {
      scope.cancel();
      setLoading(false);
    },
  };
}

function ListState({
  list,
  what,
  retry,
}: {
  list: { rows?: unknown[]; loading: boolean; error: string };
  what: string;
  retry: () => void;
}) {
  if (list.error)
    return (
      <p role="alert" className="notice error">
        Could not load {what}: {list.error}{' '}
        <button type="button" onClick={retry}>
          Try again
        </button>
      </p>
    );
  if (!list.rows && list.loading) return <p className="muted">Loading {what}…</p>;
  return null;
}

/* Profile */

export function Profile({
  onProfile,
  onSessionExpired,
}: { onProfile?: (account: Account) => void } & Expired) {
  const feedback = useFeedback({ onSessionExpired });
  const reads = useOperationScope('you-profile');
  const [profile, setProfile] = useState<Account>();
  const [name, setName] = useState('');
  const [preferences, setPreferences] = useState<MetadataPreferences>();
  const [language, setLanguage] = useState('');
  const [loadError, setLoadError] = useState('');
  const [busy, setBusy] = useState(false);
  async function load() {
    setLoadError('');
    await reads.run(
      (attempt) =>
        Promise.all([
          api<Account>('/me/profile', { signal: attempt.signal, operation: 'Load your profile' }),
          api<MetadataPreferences>('/me/metadata-preferences', {
            signal: attempt.signal,
            operation: 'Load your language',
          }),
        ]),
      {
        success: ([account, saved]) => {
          setProfile(account);
          setName(account.display_name);
          onProfile?.(account);
          setPreferences(saved);
          setLanguage(saved.language);
        },
        failure: (error) => {
          if (signedOut(error)) onSessionExpired();
          else setLoadError(requestErrorMessage(error));
        },
      },
    );
  }
  useEffect(() => {
    void load();
  }, []);
  async function saveName() {
    if (!profile) return;
    setBusy(true);
    feedback.clear();
    try {
      const account = await api<Account>('/me/profile', {
        method: 'PUT',
        body: JSON.stringify({ expected_revision: profile.revision, display_name: name }),
      });
      setProfile(account);
      setName(account.display_name);
      onProfile?.(account);
      feedback.say('Display name saved.');
    } catch (error) {
      feedback.fail(error);
    } finally {
      setBusy(false);
    }
  }
  async function saveLanguage() {
    if (!preferences) return;
    setBusy(true);
    feedback.clear();
    try {
      const saved = await api<MetadataPreferences>('/me/metadata-preferences', {
        method: 'PUT',
        body: JSON.stringify({ expected_revision: preferences.revision, language }),
      });
      setPreferences(saved);
      setLanguage(saved.language);
      feedback.say('Language saved.');
    } catch (error) {
      feedback.fail(error);
    } finally {
      setBusy(false);
    }
  }
  const unsaved =
    (!!profile && name !== profile.display_name) ||
    (!!preferences && language !== preferences.language);
  return (
    <div className="settings-you" data-unsaved={unsaved} aria-busy={busy}>
      {loadError && (
        <p role="alert" className="notice error">
          Could not load your profile: {loadError}{' '}
          <button type="button" onClick={() => void load()}>
            Try again
          </button>
        </p>
      )}
      {!profile && !loadError && <p className="muted">Loading…</p>}
      {profile && (
        <section aria-label="Your account">
          <dl className="settings-facts">
            <dt>Username</dt>
            <dd>{profile.username}</dd>
            {profile.administrator && (
              <>
                <dt>Role</dt>
                <dd>Server administrator</dd>
              </>
            )}
          </dl>
          <form
            onSubmit={(event) => {
              event.preventDefault();
              void saveName();
            }}
          >
            <label>
              Display name
              <input
                value={name}
                maxLength={256}
                onChange={(event) => setName(event.target.value)}
                disabled={busy}
              />
            </label>
            <p className="muted">
              Shown in the sidebar instead of your username. You still sign in with your username.
            </p>
            <button disabled={busy || !name.trim() || name === profile.display_name}>
              Save profile
            </button>
          </form>
        </section>
      )}
      {preferences && (
        <section aria-label="Language for names">
          <h3>Language for names</h3>
          <p className="muted">
            When an online lookup finds album and track names in several languages or scripts, names
            in this language are picked first. Use a language tag such as en, ja or fr.
          </p>
          <form
            onSubmit={(event) => {
              event.preventDefault();
              void saveLanguage();
            }}
          >
            <label>
              Language tag
              <input
                value={language}
                onChange={(event) => setLanguage(event.target.value)}
                maxLength={35}
                placeholder="en"
                disabled={busy}
              />
            </label>
            <button disabled={busy || !language.trim() || language === preferences.language}>
              Save language
            </button>
          </form>
        </section>
      )}
      {feedback.view}
    </div>
  );
}

/* Sign-in: password, passkeys and recovery codes */

export function SignIn({
  onRecoveryCodesIssued,
  onSessionExpired,
}: { onRecoveryCodesIssued?: () => void } & Expired) {
  const feedback = useFeedback({ onSessionExpired });
  const reads = useOperationScope('you-sign-in');
  const passkeys = usePagedList<Passkey>('/security/passkeys', 'Load passkeys', {
    onSessionExpired,
  });
  const [features, setFeatures] = useState<Features>();
  const [profile, setProfile] = useState<Account>();
  const [recovery, setRecovery] = useState<RecoveryStatus>();
  const [loadError, setLoadError] = useState('');
  const [password, setPassword] = useState('');
  const [confirmation, setConfirmation] = useState('');
  const [changed, setChanged] = useState(false);
  const [codes, setCodes] = useState<string[]>();
  const [busy, setBusy] = useState(false);
  // While new recovery codes are being made the old ones already stop
  // working, so leaving then would lose the only copy of the new ones.
  const [makingCodes, setMakingCodes] = useState(false);
  async function load() {
    setLoadError('');
    await reads.run(
      (attempt) =>
        Promise.all([
          api<Features>('/features', { signal: attempt.signal }),
          api<Account>('/me/profile', { signal: attempt.signal, operation: 'Load your account' }),
          api<RecoveryStatus>('/security/recovery-codes', {
            signal: attempt.signal,
            operation: 'Load recovery codes',
          }),
        ]),
      {
        success: ([nextFeatures, account, status]) => {
          setFeatures(nextFeatures);
          setProfile(account);
          setRecovery(status);
        },
        failure: (error) => {
          if (signedOut(error)) onSessionExpired();
          else setLoadError(requestErrorMessage(error));
        },
      },
    );
  }
  useEffect(() => {
    void load();
  }, []);
  async function act(work: () => Promise<void>) {
    if (busy) return;
    setBusy(true);
    feedback.clear();
    try {
      await work();
    } catch (error) {
      feedback.fail(error);
    } finally {
      setBusy(false);
    }
  }
  const changePassword = () =>
    act(async () => {
      if (!profile) return;
      const revision = await api<number>('/security/password', {
        method: 'PUT',
        body: JSON.stringify({
          expected_revision: profile.revision,
          new_password: password,
          confirmation,
        }),
      });
      setProfile({ ...profile, revision });
      setPassword('');
      setConfirmation('');
      setChanged(true);
      feedback.say('Password changed. Your other browsers and apps are still signed in.');
    });
  const signOutElsewhere = () =>
    act(async () => {
      await api('/security/revoke-other-access', { method: 'POST' });
      setChanged(false);
      feedback.say(
        'Signed out everywhere else. This browser is still signed in; apps need approving again.',
      );
    });
  const addPasskey = () =>
    act(async () => {
      passkeys.cancel();
      // Cancelling "Confirm it is you" first ends with an AbortError; say so plainly.
      try {
        await registerPasskey();
      } catch (error) {
        if (error instanceof DOMException && error.name === 'AbortError')
          throw new Error('No passkey was added.');
        throw error;
      }
      await passkeys.load();
      feedback.say('Passkey added. You can now sign in with it.');
    });
  const removePasskey = (passkey: Passkey) => {
    if (
      !window.confirm(
        `Remove the passkey “${passkey.label}”?\n\nYou won’t be able to sign in with it any more. Browsers already signed in stay signed in, and your password still works.`,
      )
    )
      return;
    void act(async () => {
      passkeys.cancel();
      await api(`/security/passkeys/${passkey.id}?expected_revision=${passkey.revision}`, {
        method: 'DELETE',
      });
      await passkeys.load();
      feedback.say(`Passkey “${passkey.label}” removed.`);
    });
  };
  const makeCodes = () => {
    if (
      recovery?.made_at &&
      !window.confirm('Make new recovery codes?\n\nYour current codes stop working straight away.')
    )
      return;
    void act(async () => {
      setCodes(undefined);
      setMakingCodes(true);
      const made = await api<string[]>('/security/recovery-codes', { method: 'POST' }).finally(() =>
        setMakingCodes(false),
      );
      setCodes(made);
      setRecovery({
        unused: made.length,
        made_at: new Date().toISOString(),
        ever_made: true,
        ask: false,
      });
      window.dispatchEvent(new Event(recoveryCodesMadeEvent));
      onRecoveryCodesIssued?.();
    });
  };
  async function copyCodes() {
    if (!codes) return;
    try {
      await navigator.clipboard.writeText(codes.join('\n'));
      feedback.say('Codes copied.');
    } catch {
      feedback.say('Copying failed. Select the codes and copy them yourself.');
    }
  }
  function downloadCodes() {
    if (!codes) return;
    const url = URL.createObjectURL(new Blob([codes.join('\n') + '\n'], { type: 'text/plain' }));
    const link = document.createElement('a');
    link.href = url;
    link.download = 'junk-collector-recovery-codes.txt';
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
    feedback.say('Codes downloaded. Keep the file somewhere private.');
  }
  const count = passkeys.rows?.length ?? 0;
  return (
    <div
      className="settings-you"
      data-unsaved={!!codes || makingCodes || !!password || !!confirmation}
      aria-busy={busy}
    >
      {loadError && (
        <p role="alert" className="notice error">
          Could not load your sign-in details: {loadError}{' '}
          <button type="button" onClick={() => void load()}>
            Try again
          </button>
        </p>
      )}
      <p>
        You sign in with your password
        {count > 0 ? (
          <> or {count === 1 ? 'your passkey' : `one of your ${count} passkeys`}</>
        ) : null}
        . Recovery codes get you back in if you forget your password.
      </p>
      <section aria-label="Password">
        <h3>Password</h3>
        <p className="muted">
          Changing your password doesn’t sign out your other browsers or apps. To sign them out too,
          use “Sign out everywhere else” afterwards.
        </p>
        <form
          onSubmit={(event) => {
            event.preventDefault();
            void changePassword();
          }}
        >
          <label>
            New password
            <input
              required
              type="password"
              autoComplete="new-password"
              minLength={12}
              maxLength={1024}
              value={password}
              onChange={(event) => setPassword(event.target.value)}
              disabled={busy}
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
              disabled={busy}
            />
          </label>
          <p className="muted">At least 12 characters.</p>
          {confirmation && password !== confirmation && (
            <p role="alert" className="error">
              The passwords do not match.
            </p>
          )}
          <button disabled={busy || !profile || password.length < 12 || password !== confirmation}>
            Change password
          </button>
        </form>
        {changed && (
          <p>
            <button type="button" disabled={busy} onClick={() => void signOutElsewhere()}>
              Sign out everywhere else
            </button>
          </p>
        )}
      </section>
      <section aria-label="Passkeys">
        <h3>Passkeys</h3>
        <p className="muted">
          A passkey signs you in with this device’s fingerprint, face or screen lock instead of your
          password. Your password keeps working.
        </p>
        <ListState list={passkeys} what="passkeys" retry={() => void passkeys.load()} />
        {passkeys.rows &&
          (passkeys.rows.length ? (
            <ul className="you-rows">
              {passkeys.rows.map((passkey) => (
                <li key={passkey.id}>
                  <span>
                    {passkey.label}
                    <small>Added {day(passkey.created_at)}</small>
                  </span>
                  <button
                    type="button"
                    aria-label={`Remove passkey ${passkey.label}`}
                    disabled={busy}
                    onClick={() => removePasskey(passkey)}
                  >
                    Remove
                  </button>
                </li>
              ))}
            </ul>
          ) : (
            <p className="muted">No passkeys yet.</p>
          ))}
        {passkeys.cursor && (
          <button
            type="button"
            disabled={busy || passkeys.loading}
            onClick={() => void passkeys.more()}
          >
            More passkeys
          </button>
        )}
        {features &&
          (features.passkeys ? (
            <button type="button" disabled={busy} onClick={() => void addPasskey()}>
              Add a passkey
            </button>
          ) : (
            <p className="muted">
              {features.passkeys_unavailable_reason === 'dns_name_required'
                ? 'Passkeys need the server to be reached by a name over HTTPS, not by an IP address.'
                : 'Passkeys need the server to be reached over HTTPS with a certificate this browser trusts.'}
            </p>
          ))}
      </section>
      <section aria-label="Recovery codes">
        <h3>Recovery codes</h3>
        <p className="muted">
          If you forget your password, a recovery code lets you set a new one. Each code works once.
          Using one signs you out of every browser and app and cancels your other codes, so make new
          ones afterwards.
        </p>
        {recovery && !codes && (
          <p>
            {recovery.made_at
              ? `You have ${plural(recovery.unused, 'unused code')}, made ${day(recovery.made_at)}.`
              : recovery.ever_made
                ? 'You have no recovery codes: your last set was used or cancelled. Make new ones.'
                : 'You have no recovery codes yet.'}
          </p>
        )}
        {codes ? (
          <div className="you-codes-shown">
            <p className="notice">
              Save these codes now, somewhere only you can reach, such as a password manager. They
              won’t be shown again.
            </p>
            <ol className="you-codes" aria-label="Recovery codes">
              {codes.map((code) => (
                <li key={code}>
                  <code>{code}</code>
                </li>
              ))}
            </ol>
            <div className="you-actions">
              <button type="button" onClick={() => void copyCodes()}>
                Copy codes
              </button>
              <button type="button" onClick={downloadCodes}>
                Download codes
              </button>
              <button
                type="button"
                className="primary"
                onClick={() => {
                  setCodes(undefined);
                  feedback.clear();
                }}
              >
                I’ve saved them
              </button>
            </div>
          </div>
        ) : (
          recovery && (
            <button type="button" disabled={busy} onClick={makeCodes}>
              {recovery.made_at ? 'Replace recovery codes' : 'Make recovery codes'}
            </button>
          )
        )}
      </section>
      {feedback.view}
    </div>
  );
}

/* Devices and apps: browsers, apps, connecting an app and the certificate */

export function DevicesAndApps({ onSessionExpired }: Expired) {
  const feedback = useFeedback({ onSessionExpired });
  const browsers = usePagedList<Session>('/security/sessions', 'Load browsers', {
    onSessionExpired,
  });
  const apps = usePagedList<NativeDevice>('/security/native-devices', 'Load apps', {
    onSessionExpired,
  });
  const commands = useOperationScope('you-devices');
  const [busy, setBusy] = useState(false);
  function signOutBrowser(session: Session) {
    browsers.cancel();
    setBusy(true);
    feedback.clear();
    void commands.run(
      async (attempt) => {
        try {
          // "review": if signing in again replaced this browser's session, the
          // list has changed, so show it again instead of acting on a stale row.
          await attempt.wait(
            api(`/devices/${session.id}`, {
              method: 'DELETE',
              authenticationPolicy: 'review',
              signal: attempt.signal,
            }),
          );
          if (session.current) {
            attempt.commit(onSessionExpired);
            return;
          }
          return `Signed out “${session.label}”.`;
        } catch (error) {
          if (!isApiRequestError(error) || error.code !== 'authentication_review_required')
            throw error;
          return error.message;
        }
      },
      {
        success: (message) => {
          if (message) {
            feedback.say(message);
            void browsers.load();
          }
        },
        failure: feedback.fail,
        settled: () => setBusy(false),
      },
    );
  }
  async function act(work: () => Promise<void>) {
    if (busy) return;
    setBusy(true);
    feedback.clear();
    try {
      await work();
    } catch (error) {
      feedback.fail(error);
    } finally {
      setBusy(false);
    }
  }
  const removeApp = (device: NativeDevice) => {
    if (
      !window.confirm(
        `Remove “${device.label}”?\n\nIt stops working straight away. To use it again, connect it again with a new code. Your other browsers and apps stay signed in.`,
      )
    )
      return;
    void act(async () => {
      apps.cancel();
      await api(`/security/native-devices/${device.id}?expected_revision=${device.revision}`, {
        method: 'DELETE',
      });
      await apps.load();
      feedback.say(`“${device.label}” removed.`);
    });
  };
  const signOutElsewhere = () =>
    act(async () => {
      browsers.cancel();
      apps.cancel();
      await api('/security/revoke-other-access', { method: 'POST' });
      await Promise.all([browsers.load(), apps.load()]);
      feedback.say(
        'Signed out everywhere else. This browser is still signed in; apps need approving again.',
      );
    });
  return (
    <div className="settings-you" aria-busy={busy}>
      <p>
        Every browser and app signed in to your account. Signing one out takes effect straight away.
      </p>
      <section aria-label="Browsers">
        <h3>Browsers</h3>
        <ListState list={browsers} what="browsers" retry={() => void browsers.load()} />
        {browsers.rows && (
          <ul className="you-rows">
            {browsers.rows.map((session) => (
              <li key={session.id} className="stored-file">
                <span>
                  <span>
                    {session.label}
                    {session.current && <strong> · This browser</strong>}
                  </span>
                  <small>Signed in {day(session.created_at)}</small>
                </span>
                <button
                  type="button"
                  aria-label={
                    session.current ? 'Sign out this browser' : `Sign out ${session.label}`
                  }
                  disabled={busy}
                  onClick={() => signOutBrowser(session)}
                >
                  Sign out
                </button>
              </li>
            ))}
          </ul>
        )}
        {browsers.cursor && (
          <button
            type="button"
            disabled={busy || browsers.loading}
            onClick={() => void browsers.more()}
          >
            More browsers
          </button>
        )}
      </section>
      <section aria-label="Apps">
        <h3>Apps</h3>
        <ListState list={apps} what="apps" retry={() => void apps.load()} />
        {apps.rows &&
          (apps.rows.length ? (
            <ul className="you-rows">
              {apps.rows.map((device) => (
                <li key={device.id} className="stored-file">
                  <span>
                    {device.label}
                    <small>
                      Connected {day(device.created_at)} ·{' '}
                      {Date.parse(device.expires_at) > Date.now()
                        ? `Needs approving again after ${day(device.expires_at)}`
                        : `Access ended ${day(device.expires_at)}; connect it again to use it`}
                    </small>
                  </span>
                  <button
                    type="button"
                    aria-label={`Remove ${device.label}`}
                    disabled={busy}
                    onClick={() => removeApp(device)}
                  >
                    Remove
                  </button>
                </li>
              ))}
            </ul>
          ) : (
            <p className="muted">No apps are connected.</p>
          ))}
        {apps.cursor && (
          <button type="button" disabled={busy || apps.loading} onClick={() => void apps.more()}>
            More apps
          </button>
        )}
      </section>
      <section aria-label="Sign out everywhere else">
        <h3>Sign out everywhere else</h3>
        <p className="muted">
          Signs out every other browser and disconnects every app. This browser stays signed in. Use
          it if a device is lost or someone else may know your password.
        </p>
        <button type="button" disabled={busy} onClick={() => void signOutElsewhere()}>
          Sign out everywhere else
        </button>
      </section>
      {feedback.view}
      <section aria-label="Connect an app">
        <h3>Connect an app</h3>
        <p className="muted">
          Start connecting in Trash Amp. It shows an approval code; enter it here. Only approve a
          connection you started yourself.
        </p>
        <ApproveApp onSessionExpired={onSessionExpired} onApproved={() => void apps.load()} />
      </section>
      <ServerCertificate onSessionExpired={onSessionExpired} />
    </div>
  );
}

// Approving an app's connection request by the code it shows. Used in
// Devices and apps and on the /pair page the app opens.
export function ApproveApp({
  initialCode = '',
  autoFocus = false,
  onApproved,
  onBusy,
  onSessionExpired,
}: {
  initialCode?: string;
  autoFocus?: boolean;
  onApproved?: (label: string) => void;
  onBusy?: (busy: boolean) => void;
} & Expired) {
  const [code, setCode] = useState(initialCode.slice(0, 64));
  const [preview, setPreview] = useState<Enrollment>();
  const [approved, setApproved] = useState('');
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  useEffect(() => onBusy?.(busy), [busy]);
  const command = useOperationScope('approve-app');
  const failed = (value: unknown) => {
    if (signedOut(value)) onSessionExpired();
    else setError(requestErrorMessage(value));
  };
  async function inspect() {
    setBusy(true);
    setError('');
    await command.run(
      (attempt) =>
        api<Enrollment>('/enrollments/preview', {
          method: 'POST',
          signal: attempt.signal,
          body: JSON.stringify({ user_code: code.trim() }),
        }),
      { success: setPreview, failure: failed, settled: () => setBusy(false) },
    );
  }
  async function approve() {
    setBusy(true);
    setError('');
    await command.run(
      async (attempt) => {
        try {
          return await api<Enrollment>('/enrollments/approve', {
            method: 'POST',
            signal: attempt.signal,
            body: JSON.stringify({ user_code: code.trim() }),
          });
        } catch (value) {
          // The server answers a code meant for another account as if signed out;
          // if this browser is still signed in, say what happened instead.
          if (signedOut(value)) {
            await api('/me', { signal: attempt.signal });
            throw new Error(
              'That code isn’t valid for this account. Check it, or start again in Trash Amp.',
            );
          }
          throw value;
        }
      },
      {
        success: (value) => {
          setApproved(value.requested_label);
          setCode('');
          setPreview(undefined);
          onApproved?.(value.requested_label);
        },
        failure: failed,
        settled: () => setBusy(false),
      },
    );
  }
  if (approved)
    return (
      <div className="you-approved">
        <p role="status" className="notice">
          {approved} is approved. It finishes connecting by itself, then shows under Apps in
          Settings → Devices and apps, where you can remove it.
        </p>
        {!initialCode && (
          <button type="button" onClick={() => setApproved('')}>
            Approve another app
          </button>
        )}
      </div>
    );
  return (
    <form
      className="you-approve"
      data-unsaved={!!code && code !== initialCode}
      onSubmit={(event) => {
        event.preventDefault();
        void (preview ? approve() : inspect());
      }}
    >
      {preview && (
        <p>
          Allow <strong>{preview.requested_label}</strong> to access your collections? This request
          expires {new Date(preview.expires_at).toLocaleString()}.
        </p>
      )}
      <label>
        Approval code
        <input
          autoFocus={autoFocus}
          required
          autoComplete="off"
          maxLength={64}
          value={code}
          disabled={busy}
          onChange={(event) => {
            setCode(event.target.value);
            setPreview(undefined);
          }}
        />
      </label>
      <button className="primary" disabled={busy || !code.trim()}>
        {busy ? 'Working…' : preview ? 'Approve this app' : 'Check code'}
      </button>
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
    </form>
  );
}

function ServerCertificate({ onSessionExpired }: Expired) {
  const [certificate, setCertificate] = useState<{ url: string; fingerprint: string }>();
  const [error, setError] = useState('');
  const [retry, setRetry] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    let download = '';
    setCertificate(undefined);
    setError('');
    void api<Pairing>('/pairing', { signal: controller.signal })
      .then((pairing) => {
        if (controller.signal.aborted) return;
        download = URL.createObjectURL(
          new Blob([pairing.certificate_pem], { type: 'application/x-pem-file' }),
        );
        setCertificate({ url: download, fingerprint: pairing.certificate_sha256 });
      })
      .catch((value) => {
        if (controller.signal.aborted) return;
        if (signedOut(value)) onSessionExpired();
        else setError(requestErrorMessage(value));
      });
    return () => {
      controller.abort();
      if (download) URL.revokeObjectURL(download);
    };
  }, [retry]);
  return (
    <section aria-label="Server certificate">
      <h3>Server certificate</h3>
      <p className="muted">
        Apps reach this server over HTTPS. The server makes its own certificate, so a device has to
        trust it before an app can connect. A reverse proxy in front of the server may use a
        different certificate.
      </p>
      {certificate ? (
        <>
          <a
            className="certificate-download"
            href={certificate.url}
            download="junk-collector-certificate.pem"
          >
            Download the certificate
          </a>
          <p className="muted">
            Fingerprint of the downloaded file (SHA-256). Before trusting it, check it matches the
            one the server prints when it starts. Certificate viewers may show a different
            fingerprint, because they work it out from a different form of the certificate.
          </p>
          <code className="you-fingerprint">{certificate.fingerprint}</code>
        </>
      ) : error ? (
        <p role="alert" className="notice error">
          Could not load the certificate: {error}{' '}
          <button type="button" onClick={() => setRetry((value) => value + 1)}>
            Try again
          </button>
        </p>
      ) : (
        <p className="muted">Loading the certificate…</p>
      )}
      <p className="muted">
        The file holds only the public certificate. On the server computer it is also the{' '}
        <code>cert.pem</code> file named at startup; keep <code>key.pem</code>, next to it, private.
      </p>
      <details>
        <summary>Trust it on a Mac</summary>
        <ol>
          <li>
            Download the certificate above from the private management address. On the server
            computer that is <code>http://localhost:9842</code>.
          </li>
          <li>In Keychain Access, select the login keychain and choose File → Import Items.</li>
          <li>
            Open the certificate, expand Trust and set Secure Sockets Layer (SSL) to Always Trust.
          </li>
          <li>
            Restart Trash Amp and your browser, then connect to the HTTPS address the server prints
            when it starts.
          </li>
        </ol>
        <p>
          <a
            href="https://support.apple.com/guide/keychain-access/change-the-trust-settings-of-a-certificate-kyca11871/mac"
            target="_blank"
            rel="noreferrer"
          >
            Apple’s instructions for trusting a certificate
          </a>
        </p>
      </details>
      <details>
        <summary>Trust it in Trash Amp only</summary>
        <ol>
          <li>In Trash Amp, open Settings → Servers and enter the server’s address.</li>
          <li>
            Check the fingerprint above, then enter the downloaded file’s path as the owner-provided
            trust file.
          </li>
          <li>Choose Connect, then approve the code it shows under Connect an app.</li>
        </ol>
        <p className="muted">
          This does not make your browser trust the certificate. On the server computer you can
          approve the code at <code>http://localhost:9842/pair</code>, which needs no certificate.
          Never turn off certificate checks.
        </p>
      </details>
    </section>
  );
}

/* Playback */

const formats: { value: PlaybackFormat; label: string; text: string }[] = [
  {
    value: 'original',
    label: 'Original',
    text: 'Plays the imported files exactly as they are. Uses the most data, and some browsers can’t play every kind of file.',
  },
  {
    value: 'high_bandwidth',
    label: 'High Bandwidth',
    text: 'Lossless: sounds the same as the original. FLAC and MP3 files play as they are; other files are turned into FLAC as they play. Good on home Wi-Fi.',
  },
  {
    value: 'low_bandwidth',
    label: 'Low Bandwidth',
    text: 'Turned into Opus, a much smaller format, as it plays. Good on mobile data or a slow connection.',
  },
];

export function PlaybackChoices() {
  const preference = usePlaybackPreference();
  const [bitrate, setBitrate] = useState(String(preference.bitrate));
  useEffect(() => setBitrate(String(preference.bitrate)), [preference.bitrate]);
  const rate = Number(bitrate);
  return (
    <div className="settings-you">
      <fieldset className="you-choices">
        <legend>Playback format</legend>
        {formats.map((format) => (
          <label key={format.value} className="you-choice">
            <input
              type="radio"
              name="playback-format"
              checked={preference.format === format.value}
              onChange={() => setPlaybackPreference({ ...preference, format: format.value })}
            />
            <span>
              <strong>{format.label}</strong>
              <small>{format.text}</small>
            </span>
          </label>
        ))}
      </fieldset>
      {preference.format === 'low_bandwidth' && (
        <form
          onSubmit={(event) => {
            event.preventDefault();
            if (validOpusBitrate(rate)) setPlaybackPreference({ ...preference, bitrate: rate });
          }}
        >
          <label>
            Opus bitrate (kbps)
            <input
              type="number"
              required
              min={6}
              max={256}
              step={1}
              value={bitrate}
              onChange={(event) => setBitrate(event.target.value)}
            />
          </label>
          <p className="muted">
            Higher sounds better and uses more data. 128 kbps, about 1 MB a minute, sounds close to
            the original for most listening; 64 kbps saves more data.
          </p>
          <button disabled={!validOpusBitrate(rate) || rate === preference.bitrate}>
            Apply bitrate
          </button>
        </form>
      )}
      <p className="muted">
        Saved in this browser for your account. The player at the bottom of the screen has the same
        choice.
      </p>
    </div>
  );
}

/* Appearance */

const themes: { value: Appearance; label: string; text: string }[] = [
  {
    value: 'system',
    label: 'Match this device',
    text: 'Light or dark, following this device’s setting.',
  },
  { value: 'light', label: 'Light', text: 'Always light.' },
  { value: 'dark', label: 'Dark', text: 'Always dark.' },
];

export function AppearanceChoices() {
  const [appearance, setChoice] = useState(appearancePreference);
  useEffect(() => {
    const update = () => setChoice(appearancePreference());
    window.addEventListener('storage', update);
    return () => window.removeEventListener('storage', update);
  }, []);
  return (
    <div className="settings-you">
      <fieldset className="you-choices">
        <legend>Theme</legend>
        {themes.map((theme) => (
          <label key={theme.value} className="you-choice">
            <input
              type="radio"
              name="appearance"
              checked={appearance === theme.value}
              onChange={() => {
                setAppearance(theme.value);
                setChoice(theme.value);
              }}
            />
            <span>
              <strong>{theme.label}</strong>
              <small>{theme.text}</small>
            </span>
          </label>
        ))}
      </fieldset>
      <p className="muted">Saved in this browser.</p>
    </div>
  );
}
