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
