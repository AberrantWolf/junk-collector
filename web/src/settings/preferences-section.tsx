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
