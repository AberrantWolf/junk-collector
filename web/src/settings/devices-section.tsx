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

import {
  type Account,
  type Enrollment,
  type Expired,
  type Features,
  ListState,
  type MetadataPreferences,
  type NativeDevice,
  type Pairing,
  type Passkey,
  type RecoveryStatus,
  type Session,
  day,
  plural,
  recoveryCodesMadeEvent,
  signedOut,
  useFeedback,
  usePagedList,
} from './security-shared';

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
  async function inspect(targetCode = code) {
    const trimmed = targetCode.trim();
    if (!trimmed) return;
    setBusy(true);
    setError('');
    await command.run(
      (attempt) =>
        api<Enrollment>('/enrollments/preview', {
          method: 'POST',
          signal: attempt.signal,
          body: JSON.stringify({ user_code: trimmed }),
        }),
      { success: setPreview, failure: failed, settled: () => setBusy(false) },
    );
  }
  useEffect(() => {
    if (initialCode.trim()) void inspect(initialCode);
  }, [initialCode]);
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
