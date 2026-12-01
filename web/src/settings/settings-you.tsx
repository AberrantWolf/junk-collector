import React, { useEffect, useState, api, isApiRequestError } from '../shared/runtime';
import type { components } from '../generated/api';
import { LazyManagement } from '@collector/runtime';
import RemoteMediaTest from './remote-media-test';
import type { Section, SectionContext } from './settings-sections';

// Settings → You: the person's own settings. Owned by chunk S3. The forms
// load from security.js; the remote playback test needs the play queue, so
// it stays in app.js.

type RecoveryStatus = components['schemas']['RecoveryCodesStatus'];

// Matches recoveryCodesMadeEvent in security.tsx (app.js cannot import it).
const codesMade = 'collector-recovery-codes-made';

function part(name: string) {
  return ({ onSessionExpired, onRecoveryCodesIssued, onProfile }: SectionContext) => (
    <LazyManagement
      name="security"
      part={name}
      props={{ onSessionExpired, onRecoveryCodesIssued, onProfile }}
    />
  );
}
const PlaybackChoices = part('PlaybackChoices');
function Playback(context: SectionContext) {
  return (
    <>
      <PlaybackChoices {...context} />
      <h3>Test playback away from home</h3>
      <RemoteMediaTest />
    </>
  );
}

export const youSections: Section[] = [
  { id: 'profile', label: 'Profile', Component: part('Profile') },
  { id: 'sign-in', label: 'Sign-in', Component: part('SignIn') },
  { id: 'devices', label: 'Devices and apps', Component: part('DevicesAndApps') },
  { id: 'playback', label: 'Playback', Component: Playback },
  { id: 'appearance', label: 'Appearance', Component: part('AppearanceChoices') },
];

// Asks once whether the person wants recovery codes: shown until they make
// codes or answer "Not now", which the server remembers for every browser.
// It stays mounted while hidden on Settings → Sign-in, the page it points to.
export function RecoveryCodesPrompt({
  hidden,
  onSetUp,
  onSessionExpired,
}: {
  hidden?: boolean;
  onSetUp: () => void;
  onSessionExpired: () => void;
}) {
  const [ask, setAsk] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  useEffect(() => {
    const controller = new AbortController();
    api<RecoveryStatus>('/security/recovery-codes', { signal: controller.signal })
      .then((status) => {
        if (!controller.signal.aborted) setAsk(status.ask);
      })
      .catch(() => {
        /* Only a reminder: say nothing if it can't be read. */
      });
    const made = () => setAsk(false);
    window.addEventListener(codesMade, made);
    return () => {
      controller.abort();
      window.removeEventListener(codesMade, made);
    };
  }, []);
  if (!ask || hidden) return null;
  async function notNow() {
    setBusy(true);
    setError('');
    try {
      await api('/security/recovery-prompt/dismiss', { method: 'POST' });
      setAsk(false);
    } catch (value) {
      if (isApiRequestError(value) && value.code === 'unauthenticated') onSessionExpired();
      else setError('Could not save your answer. Try again.');
    } finally {
      setBusy(false);
    }
  }
  return (
    <section className="recovery-prompt" aria-label="Recovery codes reminder">
      <p>
        <strong>Set up recovery codes?</strong> If you forget your password, a recovery code lets
        you set a new one. You can also do this later in Settings → Sign-in.
      </p>
      <button
        type="button"
        className="primary"
        disabled={busy}
        onClick={() => {
          setAsk(false);
          onSetUp();
        }}
      >
        Set up recovery codes
      </button>
      <button type="button" disabled={busy} onClick={() => void notNow()}>
        Not now
      </button>
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
    </section>
  );
}
