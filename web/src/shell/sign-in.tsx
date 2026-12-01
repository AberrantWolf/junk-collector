import React, {
  useEffect,
  useRef,
  useState,
  api,
  requestErrorMessage,
  useOperationScope,
} from '../shared/runtime';
import type { components } from '../generated/api';

// Signing in, and confirming who you are again before a sensitive change.

type Features = components['schemas']['FeaturesResponse'];
type Principal = components['schemas']['Principal'];

export async function usePasskey(username: string, signal?: AbortSignal): Promise<Principal> {
  const started = await api<{
    ceremony_id: string;
    options: { publicKey: PublicKeyCredentialRequestOptionsJSON };
  }>('/auth/passkeys/login/start', { method: 'POST', signal, body: JSON.stringify({ username }) });
  const publicKey = PublicKeyCredential.parseRequestOptionsFromJSON(started.options.publicKey);
  const credential = (await navigator.credentials.get({
    publicKey,
    signal,
  })) as PublicKeyCredential | null;
  if (!credential) throw new Error('Passkey sign-in was cancelled.');
  const result = await api<{ principal: Principal }>('/auth/passkeys/login/finish', {
    method: 'POST',
    signal,
    body: JSON.stringify({ ceremony_id: started.ceremony_id, credential: credential.toJSON() }),
  });
  return result.principal;
}

export function RecentAuthentication({
  username,
  passkeys,
  onAuthenticated,
  onCancel,
}: {
  username: string;
  passkeys: boolean;
  onAuthenticated: (principal: Principal) => void;
  onCancel: () => void;
}) {
  const [password, setPassword] = useState('');
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const panel = useRef<HTMLElement>(null);
  const operation = useOperationScope(username);
  function cancel() {
    operation.cancel();
    onCancel();
  }
  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    function keydown(event: KeyboardEvent) {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopImmediatePropagation();
        cancel();
      }
      if (event.key === 'Tab' && panel.current) {
        const controls = [
          ...panel.current.querySelectorAll<HTMLElement>(
            'button:not(:disabled), input:not(:disabled)',
          ),
        ];
        const first = controls[0],
          last = controls.at(-1);
        if (event.shiftKey && document.activeElement === first) {
          event.preventDefault();
          last?.focus();
        } else if (!event.shiftKey && document.activeElement === last) {
          event.preventDefault();
          first?.focus();
        }
      }
    }
    document.addEventListener('keydown', keydown, true);
    return () => {
      operation.cancel();
      document.removeEventListener('keydown', keydown, true);
      if (previous?.isConnected) previous.focus();
    };
  }, []);
  async function authenticate(method: 'password' | 'passkey') {
    setBusy(true);
    setError('');
    await operation.run(
      async (attempt) => {
        if (method === 'passkey') await usePasskey(username, attempt.signal);
        else
          await api('/auth/login', {
            method: 'POST',
            signal: attempt.signal,
            body: JSON.stringify({ username, password, device_name: 'Web browser' }),
          });
        return api<Principal>('/me', { signal: attempt.signal });
      },
      {
        success: (value) => {
          setPassword('');
          onAuthenticated(value);
        },
        failure: (value) => setError(requestErrorMessage(value)),
        settled: () => setBusy(false),
      },
    );
  }

  return (
    <div className="modal-backdrop reauth-backdrop">
      <section
        ref={panel}
        className="modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="reauth-title"
      >
        <h2 id="reauth-title">Confirm it is you</h2>
        <p>
          Your draft is still here. Sign in again as {username}; the pending action will be
          submitted after success. Cancel to check and submit it yourself later.
        </p>
        <form
          onSubmit={(event) => {
            event.preventDefault();
            void authenticate('password');
          }}
        >
          <label>
            Password
            <input
              autoFocus
              type="password"
              autoComplete="current-password"
              value={password}
              onChange={(event) => setPassword(event.target.value)}
            />
          </label>
          <button disabled={busy || !password}>Continue</button>
        </form>
        {passkeys && (
          <button disabled={busy} onClick={() => void authenticate('passkey')}>
            Use a passkey
          </button>
        )}
        <button onClick={cancel}>Cancel and keep draft</button>
        {error && (
          <p role="alert" className="notice error">
            {error}
          </p>
        )}
      </section>
    </div>
  );
}

export function Login({
  features,
  error,
  onLogin,
}: {
  features?: Features;
  error: string;
  onLogin: (actor: Principal, recovery?: boolean) => void;
}) {
  const [enteredUsername, setEnteredUsername] = useState('');
  const [password, setPassword] = useState('');
  const [code, setCode] = useState('');
  const [newPassword, setNewPassword] = useState('');
  const [recovering, setRecovering] = useState(false);
  const [message, setMessage] = useState(error);
  const [busy, setBusy] = useState(false);
  const defaultUsername = features?.multi_user === false ? features.default_username : undefined;
  const username = defaultUsername ?? enteredUsername;
  useEffect(() => {
    setMessage(error);
  }, [error]);
  async function completeLogin(recovery = false) {
    const principal = await api<Principal>('/me');
    setPassword('');
    setCode('');
    setNewPassword('');
    onLogin(principal, recovery);
  }
  async function submitPassword() {
    setBusy(true);
    setMessage('');
    try {
      await api('/auth/login', {
        method: 'POST',
        body: JSON.stringify({ username, password, device_name: 'Web browser' }),
      });
      await completeLogin().catch((e) => {
        throw new Error(
          `Signed in, but account details could not be loaded: ${requestErrorMessage(e)} Reload the page.`,
        );
      });
    } catch (e) {
      setMessage(requestErrorMessage(e));
    } finally {
      setBusy(false);
    }
  }
  async function submitRecovery() {
    setBusy(true);
    setMessage('');
    try {
      await api('/auth/recovery', {
        method: 'POST',
        body: JSON.stringify({
          username,
          code,
          new_password: newPassword,
          device_name: 'Web browser recovery',
        }),
      });
      setCode('');
      setPassword('');
      setNewPassword('');
      await completeLogin(true).catch((e) => {
        throw new Error(
          `Account recovered and credentials changed. Account details could not be loaded: ${requestErrorMessage(e)} Reload the page; the recovery code was consumed.`,
        );
      });
    } catch (e) {
      setMessage(requestErrorMessage(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <main className="login">
      <div className="login-intro">
        <p>Junk Collector</p>
        <h1>
          Your collection,
          <br />
          with its story intact.
        </h1>
      </div>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          void (recovering ? submitRecovery() : submitPassword());
        }}
      >
        <h2>{recovering ? 'Recover your account' : 'Open your collection'}</h2>
        <p>
          {recovering
            ? 'Enter a recovery code to set a new password. This signs out other sessions and apps and replaces your recovery codes. Passkeys keep working.'
            : features && !features.administration
              ? 'This address is for browsing and playback. Use the private management address for setup and changes.'
              : null}
        </p>
        {defaultUsername ? (
          <input type="hidden" autoComplete="username" value={defaultUsername} />
        ) : (
          <label>
            Username
            <input
              required
              autoComplete="username"
              value={enteredUsername}
              onChange={(e) => setEnteredUsername(e.target.value)}
            />
          </label>
        )}{' '}
        {recovering ? (
          <>
            <label>
              Recovery code
              <input
                required
                autoComplete="off"
                value={code}
                onChange={(e) => setCode(e.target.value)}
              />
            </label>
            <label>
              New password
              <input
                required
                minLength={12}
                type="password"
                autoComplete="new-password"
                value={newPassword}
                onChange={(e) => setNewPassword(e.target.value)}
              />
            </label>
          </>
        ) : (
          <label>
            Password
            <input
              required
              type="password"
              autoComplete="current-password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
            />
          </label>
        )}
        {message && (
          <p role="alert" className="error">
            {message}
          </p>
        )}
        <button className="primary" disabled={busy}>
          {busy ? 'Working…' : recovering ? 'Use recovery code' : 'Sign in'}
        </button>
        {!recovering && features?.passkeys && (
          <button
            type="button"
            disabled={busy || !username}
            onClick={async () => {
              setBusy(true);
              setMessage('');
              try {
                await usePasskey(username);
                await completeLogin().catch((e) => {
                  throw new Error(
                    `Signed in, but account details could not be loaded: ${requestErrorMessage(e)} Reload the page.`,
                  );
                });
              } catch (e) {
                setMessage(requestErrorMessage(e));
              } finally {
                setBusy(false);
              }
            }}
          >
            Sign in with a passkey
          </button>
        )}
        <button
          type="button"
          disabled={busy}
          onClick={() => {
            setRecovering((value) => !value);
            setMessage('');
            setPassword('');
            setCode('');
            setNewPassword('');
          }}
        >
          {recovering ? 'Back to sign in' : 'Use a recovery code'}
        </button>
        {recovering && (
          <details>
            <summary>Need help recovering your account?</summary>
            <p>
              Use a registered passkey, or ask the server operator to stop the server, run{' '}
              <code>accounts</code>, then <code>recover-account --username NAME</code>. Run{' '}
              <code>paths</code> to see storage folders; if the configuration is damaged, add{' '}
              <code>--state PATH</code> pointing at the existing account-storage folder. This also
              removes passkeys. Do not create a new server profile.
            </p>
          </details>
        )}
      </form>
    </main>
  );
}
