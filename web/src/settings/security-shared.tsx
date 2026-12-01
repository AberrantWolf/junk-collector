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

export type Account = components['schemas']['AccountView'];
export type MetadataPreferences = components['schemas']['MetadataPreferences'];
export type Session = components['schemas']['SessionView'];
export type Passkey = components['schemas']['PasskeyView'];
export type NativeDevice = components['schemas']['NativeDeviceView'];
export type Features = components['schemas']['FeaturesResponse'];
export type Pairing = components['schemas']['Pairing'];
export type RecoveryStatus = components['schemas']['RecoveryCodesStatus'];
export type Enrollment = components['schemas']['EnrollmentView'];
export type Page<T> = { items: T[]; next_cursor: string | null };
export type Expired = { onSessionExpired: () => void };

// The shell listens for this to stop asking about recovery codes.
export const recoveryCodesMadeEvent = 'collector-recovery-codes-made';

export const day = (value: string) =>
  new Date(value).toLocaleDateString(undefined, {
    year: 'numeric',
    month: 'short',
    day: 'numeric',
  });
export const plural = (count: number, one: string, many = `${one}s`) =>
  `${count} ${count === 1 ? one : many}`;
export const signedOut = (error: unknown) =>
  isApiRequestError(error) && error.code === 'unauthenticated';

// One message line per section: what just happened, or why it did not.
export function useFeedback({ onSessionExpired }: Expired) {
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
export function usePagedList<T extends { id: string }>(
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

export function ListState({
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
