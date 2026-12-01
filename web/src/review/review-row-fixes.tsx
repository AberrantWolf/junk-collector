import React, {
  useEffect,
  useRef,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
} from '@collector/runtime';
import type { components } from '../generated/api';
import { fixConfirmation, rowFixes, type FixContext, type RowFix } from '../entry/entry-problems';
import { performFix } from './problem-actions';
import { uploadAsset } from '../entry/asset-upload';
import {
  IMAGE_ACCEPT,
  fileProblem,
  stillSaving,
  STILL_SAVING_MESSAGE,
  uploadRefused,
} from '../entry/attachments-model';

// The buttons on one Review row. Each does its row's first reason's way out
// in one step, the same fix the entry page's problem strip makes for it
// (entry-problems.ts decides which). A row whose reason has no one-step fix
// has no button: opening the row reaches the place to fix it. A fix that
// deletes something asks first. A failure stays on the row, which keeps
// showing until the list says the reason is gone.

type S = components['schemas'];
type Reason = S['ReviewReasonView'];
type Review = S['MetadataReviewView'];
type Props = {
  reasons: readonly Reason[];
  // The entry the row is; absent for an import that never became an entry.
  entry?: { id: string; collection_id: string; title: string };
  context: FixContext;
  onRemove: (item: string) => void;
  onOpenSettings: (section: string) => void;
  // Absent: ways out on the import's own page get no button.
  onOpenWork?: (work: string) => void;
  // A fix went through; the list and its counts read again.
  onDone: () => void;
  onSessionExpired: () => void;
};

// Uploads a picture as the entry's cover and uses it, as the Identity tab's
// upload does. The caller keeps `key` for a retry of the same file, so a
// retry after a lost answer reuses the cover the first try saved.
async function uploadCover(
  entry: { id: string; collection_id: string },
  file: File,
  key: string,
  signal: AbortSignal,
) {
  const asset = await uploadAsset({
    collection: entry.collection_id,
    subject: { kind: 'item', id: entry.id },
    kind: 'cover',
    visibility: 'shared',
    label: '',
    file,
    key,
    signal,
  });
  const review = await api<Review>(`/items/${entry.id}/metadata`, { signal });
  await api<Review>(`/items/${entry.id}/metadata`, {
    method: 'PUT',
    body: JSON.stringify({
      expected_revision: review.revision,
      change: { change: 'set_artwork_choice', asset_id: asset.id },
    }),
    signal,
  });
}

export default function ReviewRowFixes({
  reasons,
  entry,
  context,
  onRemove,
  onOpenSettings,
  onOpenWork,
  onDone,
  onSessionExpired,
}: Props) {
  const fixes = rowFixes(reasons, context, !!entry).filter(
    (value) => value.fix.kind !== 'work' || onOpenWork,
  );
  const [busy, setBusy] = useState('');
  const [error, setError] = useState('');
  // A cover upload whose answer was lost: trying again sends the same file
  // under the same key.
  const [pendingCover, setPendingCover] = useState<{ file: File; key: string }>();
  const picker = useRef<HTMLInputElement>(null);
  const lifetime = useRef(new AbortController());
  useEffect(() => {
    const controller = new AbortController();
    lifetime.current = controller;
    return () => controller.abort();
  }, []);
  if (!fixes.length) return null;
  const what = entry?.title ?? 'this import';
  function failed(e: unknown) {
    if (lifetime.current.signal.aborted || (e instanceof DOMException && e.name === 'AbortError'))
      return;
    if (isApiRequestError(e) && e.code === 'unauthenticated') {
      onSessionExpired();
      return;
    }
    setError(requestErrorMessage(e));
  }
  async function run(label: string, work: () => Promise<string | undefined | void>) {
    setBusy(label);
    setError('');
    try {
      const problem = await work();
      if (lifetime.current.signal.aborted) return;
      if (problem) setError(problem);
      onDone();
    } catch (e) {
      failed(e);
    } finally {
      if (!lifetime.current.signal.aborted) setBusy('');
    }
  }
  async function cover(file: File, key: string) {
    const problem = fileProblem(file, ['image']);
    if (problem) {
      setError(problem);
      return;
    }
    setPendingCover({ file, key });
    await run('Uploading the cover…', async () => {
      try {
        await uploadCover(entry!, file, key, lifetime.current.signal);
        setPendingCover(undefined);
      } catch (e) {
        // Only a refusal means nothing was saved; anything else may have saved
        // the cover, so the retry keeps the key.
        if (isApiRequestError(e) && uploadRefused(e.status, e.code)) setPendingCover(undefined);
        if (isApiRequestError(e) && stillSaving(e.status, e.code))
          throw new Error(STILL_SAVING_MESSAGE);
        throw e;
      }
    });
  }
  function press(fix: RowFix, reason: Reason, label: string) {
    if (fix.kind === 'remove') {
      if (entry) onRemove(entry.id);
      return;
    }
    if (fix.kind === 'settings') {
      onOpenSettings(fix.section);
      return;
    }
    if (fix.kind === 'work') {
      onOpenWork?.(fix.work);
      return;
    }
    if (fix.kind === 'cover') {
      picker.current?.click();
      return;
    }
    const question = fixConfirmation(fix, !!entry);
    if (question && !window.confirm(question)) return;
    void run(fix.kind === 'verify' ? 'Checking the files…' : `${label}…`, () =>
      performFix(fix, reason, { item: entry?.id, signal: lifetime.current.signal }),
    );
  }
  return (
    <div className="review-action review-row-fixes" aria-busy={!!busy}>
      {fixes.map(({ reason, label, action, fix }) => (
        <button
          key={action}
          type="button"
          disabled={!!busy}
          aria-label={`${label}: ${what}`}
          onClick={() => press(fix, reason, label)}
        >
          {label}
        </button>
      ))}
      {fixes.some((value) => value.fix.kind === 'cover') && (
        <input
          ref={picker}
          type="file"
          hidden
          accept={IMAGE_ACCEPT}
          onChange={(event) => {
            const file = event.target.files?.[0];
            event.target.value = '';
            if (file) void cover(file, crypto.randomUUID());
          }}
        />
      )}
      {busy && <small role="status">{busy}</small>}
      {error && (
        <p role="alert" className="review-row-error">
          {error}
          {pendingCover && (
            <>
              {' '}
              <button
                type="button"
                disabled={!!busy}
                onClick={() => void cover(pendingCover.file, pendingCover.key)}
              >
                Try again
              </button>
            </>
          )}
        </p>
      )}
    </div>
  );
}
