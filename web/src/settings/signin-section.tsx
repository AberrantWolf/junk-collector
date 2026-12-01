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
