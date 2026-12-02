import React, {
  useState,
  useEffect,
  api,
  isApiRequestError,
  requestErrorMessage,
} from '../shared/runtime';
import { LazyManagement } from '@collector/runtime';

// The page an app opens to be approved (/pair?code=…). The form itself is
// the one in Settings → Devices and apps.
export default function PairDevice({
  onSignOut,
  onSessionExpired,
}: {
  onSignOut: () => void;
  onSessionExpired: () => void;
}) {
  const [account, setAccount] = useState('');
  const [error, setError] = useState('');
  const [approved, setApproved] = useState(false);
  const [busy, setBusy] = useState(false);
  const [code] = useState(
    () => new URLSearchParams(location.search).get('code')?.slice(0, 64) || '',
  );
  useEffect(() => {
    const controller = new AbortController();
    api<{ username: string }>('/me/profile', { signal: controller.signal })
      .then((value) => setAccount(value.username))
      .catch((e) => {
        if (!controller.signal.aborted) {
          if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
          else setError(`Could not load your account: ${requestErrorMessage(e)}`);
        }
      });
    return () => controller.abort();
  }, []);
  return (
    <main className="login">
      <section>
        <p className="eyebrow">Connect an app</p>
        <h1>{approved ? 'App approved' : 'Connect Trash Amp'}</h1>
        {!approved && (
          <>
            <p>
              {code
                ? 'Confirm the code matches Trash Amp. Only approve a connection you started.'
                : 'Enter the code shown in Trash Amp. Only approve a connection you started.'}
            </p>
            <p>
              Signed in as <strong>{account || 'your current account'}</strong>.
            </p>
          </>
        )}
        <LazyManagement
          name="security"
          part="ApproveApp"
          props={{
            initialCode: code,
            autoFocus: true,
            onApproved: () => setApproved(true),
            onBusy: setBusy,
            onSessionExpired,
          }}
        />
        {approved ? (
          <a href="/">Open library</a>
        ) : (
          <button disabled={busy} onClick={onSignOut}>
            Sign in as another account
          </button>
        )}
        {error && (
          <p role="alert" className="error">
            {error}
          </p>
        )}
      </section>
    </main>
  );
}
