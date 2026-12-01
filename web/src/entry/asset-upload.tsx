import React, {
  useEffect,
  useRef,
  useState,
  api,
  useOperationScope,
  isApiRequestError,
  requestErrorMessage,
  startUpload,
  updateUpload,
  finishUpload,
  failUpload,
} from '@collector/runtime';
import type { components } from '../generated/api';
import {
  IMAGE_ACCEPT,
  MAX_ATTACHMENT_BYTES,
  STILL_SAVING_MESSAGE,
  afterFailure,
  canSend,
  fileProblem,
  sizeText,
  stageFiles,
  stillSaving,
  stoppedUpload,
  uploadBarLabel,
  uploadRefused,
  uploadRequest,
  type UploadRow,
} from './attachments-model';

// Sending pictures and documents to the server. Owned by chunk E5.
//
// Two users: the Attachments tab adds many files at once through
// useAttachmentUploads, and the Identity tab's cover upload is CoverUpload.
// Both send each file once under an idempotency key, so a retry after a lost
// answer returns the attachment the first try saved rather than a second copy.
type Item = components['schemas']['PresentedItem'];
type Asset = components['schemas']['PresentedAsset'];
type AssetKind = components['schemas']['AssetKind'];
type Visibility = components['schemas']['Visibility'];

export type AssetUploadRequest = {
  collection: string;
  subject: { kind: 'item' | 'specimen' | 'component'; id: string };
  kind: AssetKind;
  visibility: Visibility;
  label: string;
  file: Blob;
  key: string;
  signal?: AbortSignal;
};

// One upload. The caller keeps `key` for a retry of the same file and
// choices; a new key means a new attachment. While the server says an
// earlier try under the same key is still being saved, this waits and asks
// again with that key, so the answer is that try's attachment rather than a
// second one. After about half a minute it gives up and leaves the key with
// the caller.
export async function uploadAsset({
  collection,
  subject,
  kind,
  visibility,
  label,
  file,
  key,
  signal,
}: AssetUploadRequest): Promise<Asset> {
  const query = new URLSearchParams({
    subject_kind: subject.kind,
    subject_id: subject.id,
    kind,
    visibility,
    alt_text: label,
  });
  for (let attempt = 0; ; attempt++) {
    try {
      return await api<Asset>(`/collections/${encodeURIComponent(collection)}/assets?${query}`, {
        method: 'POST',
        headers: { 'Idempotency-Key': key },
        body: file,
        signal,
      });
    } catch (error) {
      if (!(isApiRequestError(error) && stillSaving(error.status, error.code)) || attempt >= 30)
        throw error;
      await new Promise<void>((resolve, reject) => {
        signal?.throwIfAborted();
        const timer = setTimeout(resolve, 1000);
        signal?.addEventListener(
          'abort',
          () => {
            clearTimeout(timer);
            reject(signal.reason);
          },
          { once: true },
        );
      });
    }
  }
}

// ---- Attachments tab: a list of files per entry ----
//
// The list lives outside React, one per entry, so switching tabs or leaving
// the entry while files are sent neither stops them nor forgets the ones
// still waiting. While files are sent the list is also in the app's upload
// registry (uploads.ts): the upload bar shows it on every page with any
// failure, and signing out asks first. Reloading or closing the page would
// drop the list, so the browser asks first while any file can still be sent.
// `saved` counts changes the entry may have had; `delivered` how many of
// them the page has reloaded the entry for. `batch` counts the bytes sent
// since sending last started, for the upload bar.
type Lane = {
  item: string;
  title: string;
  collection: string;
  rows: UploadRow[];
  running: boolean;
  saved: number;
  delivered: number;
  added: string[];
  version: number;
  listeners: Set<() => void>;
  batch: { sent: number; total: number };
};
const lanes = new Map<string, Lane>();

function lane(item: Pick<Item, 'id' | 'collection_id' | 'title'>): Lane {
  let value = lanes.get(item.id);
  if (!value) {
    value = {
      item: item.id,
      title: item.title,
      collection: item.collection_id,
      rows: [],
      running: false,
      saved: 0,
      delivered: 0,
      added: [],
      version: 0,
      listeners: new Set(),
      batch: { sent: 0, total: 0 },
    };
    lanes.set(item.id, value);
  }
  value.title = item.title;
  return value;
}
function changed(value: Lane) {
  value.version++;
  for (const listener of value.listeners) listener();
  guardUnload();
}
function setRows(value: Lane, rows: UploadRow[]) {
  value.rows = rows;
  changed(value);
}
function patch(value: Lane, id: string, update: (row: UploadRow) => UploadRow) {
  setRows(
    value,
    value.rows.map((row) => (row.id === id ? update(row) : row)),
  );
}

const registryKey = (value: Lane) => `attachments:${value.item}`;
const queuedRows = (value: Lane) =>
  value.rows.filter((row) => row.status === 'waiting' || row.status === 'uploading');
// Lists the files being sent in the registry; files added to a running batch
// add to its total.
function announce(value: Lane) {
  const queued = queuedRows(value);
  startUpload(registryKey(value), uploadBarLabel(queued.length, value.title), '', {
    entryId: value.item,
  });
  updateUpload(
    registryKey(value),
    value.batch.sent,
    value.batch.sent +
      queued.filter((row) => row.status === 'waiting').reduce((sum, row) => sum + row.file.size, 0),
  );
}
// After sending stops: listed as stopped while any file failed (until it is
// sent or given up), and gone once nothing is left to send.
function settle(value: Lane) {
  const key = registryKey(value);
  if (queuedRows(value).length) return;
  const failed = value.rows.filter((row) => row.status === 'failed' && !row.problem);
  if (!failed.length) {
    finishUpload(key);
    return;
  }
  // The label is set again so it counts the failed files, not the batch.
  const stopped = stoppedUpload(failed, value.title);
  startUpload(key, stopped.label, '', { entryId: value.item });
  failUpload(key, stopped.reason);
}

const warn = (event: BeforeUnloadEvent) => {
  event.preventDefault();
  event.returnValue = '';
};
let guarding = false;
// Files that can never be sent (wrong type, too large) are not worth a
// warning.
function guardUnload() {
  const pending = [...lanes.values()].some((value) => value.rows.some((row) => !row.problem));
  if (pending === guarding) return;
  guarding = pending;
  if (pending) window.addEventListener('beforeunload', warn);
  else window.removeEventListener('beforeunload', warn);
}
// Another account's files must never be sent as this one, so a change of
// account drops every list. Signing out asks first while files are sent.
window.addEventListener('collector-api-identity-changed', () => {
  for (const value of lanes.values()) {
    value.rows = [];
    changed(value);
    finishUpload(registryKey(value));
  }
  lanes.clear();
  guardUnload();
});

// Sends waiting rows one at a time, so one large file does not slow the
// others' starts and a failure leaves the rest to carry on.
async function pump(value: Lane) {
  if (value.running) return;
  value.running = true;
  try {
    for (;;) {
      const row = value.rows.find((candidate) => candidate.status === 'waiting');
      if (!row) break;
      const key = row.key || crypto.randomUUID();
      patch(value, row.id, (current) => ({
        ...current,
        status: 'uploading',
        key,
        locked: true,
        error: undefined,
      }));
      try {
        const request = uploadRequest(row);
        await uploadAsset({ collection: value.collection, ...request, file: row.file, key });
        value.added = [...value.added, request.label];
        value.saved++;
        setRows(
          value,
          value.rows.filter((current) => current.id !== row.id),
        );
      } catch (error) {
        // Without an answer the browser's own wording ("Failed to fetch") says
        // little, so say what happened.
        const message = isApiRequestError(error)
          ? requestErrorMessage(error)
          : 'The connection dropped before the server answered.';
        patch(value, row.id, (current) =>
          afterFailure(
            current,
            isApiRequestError(error) ? { status: error.status, code: error.code } : {},
            message,
          ),
        );
      }
      value.batch = { ...value.batch, sent: value.batch.sent + row.file.size };
      if (queuedRows(value).length) announce(value);
    }
  } finally {
    value.running = false;
    settle(value);
  }
}

export type AttachmentUploads = {
  rows: UploadRow[];
  // Names of files added since the last notice was shown.
  added: string[];
  add(files: File[]): void;
  update(
    id: string,
    change: Partial<Pick<UploadRow, 'name' | 'kind' | 'visibility' | 'subject'>>,
  ): void;
  discard(id: string): void;
  send(id?: string): void;
  clearAdded(): void;
};

// `onRefreshed` receives the entry as it is after files were added, so the
// lists below show them; `onRefreshFailed` says when that reload failed.
export function useAttachmentUploads(
  item: Item,
  onRefreshed: (item: Item) => void,
  onRefreshFailed: (error: unknown) => void,
): AttachmentUploads {
  const value = lane(item);
  const [, render] = useState(0);
  useEffect(() => {
    const listener = () => render(value.version);
    value.listeners.add(listener);
    render(value.version);
    return () => {
      value.listeners.delete(listener);
    };
  }, [value]);
  const callbacks = useRef({ onRefreshed, onRefreshFailed });
  callbacks.current = { onRefreshed, onRefreshFailed };
  const refresh = useOperationScope(`attachments:${item.id}`);
  // Files saved while this tab was closed are shown once it opens again.
  useEffect(() => {
    if (value.saved === value.delivered) return;
    const target = value.saved;
    void refresh.run(
      (attempt) =>
        attempt.wait(
          api<Item>(`/items/${encodeURIComponent(item.id)}`, { signal: attempt.signal }),
        ),
      {
        success: (next) => {
          value.delivered = Math.max(value.delivered, target);
          callbacks.current.onRefreshed(next);
        },
        failure: (error) => {
          if (!(error instanceof DOMException && error.name === 'AbortError'))
            callbacks.current.onRefreshFailed(error);
        },
      },
    );
  }, [value, value.saved]);
  return {
    rows: value.rows,
    added: value.added,
    add(files) {
      setRows(value, [...value.rows, ...stageFiles(files, item, () => crypto.randomUUID())]);
    },
    update(id, change) {
      patch(value, id, (row) =>
        row.locked || row.status === 'uploading' || row.status === 'waiting'
          ? row
          : { ...row, ...change },
      );
    },
    // A row given up after a try that may have saved it could still have
    // added the file, so the entry is reloaded to show it if it did.
    discard(id) {
      const row = value.rows.find((current) => current.id === id);
      if (!row || row.status === 'uploading') return;
      if (row.locked) value.saved++;
      setRows(
        value,
        value.rows.filter((current) => current.id !== id),
      );
      if (!value.running) settle(value);
    },
    send(id) {
      if (!queuedRows(value).length) value.batch = { sent: 0, total: 0 };
      setRows(
        value,
        value.rows.map((row) =>
          (id === undefined || row.id === id) && canSend(row)
            ? { ...row, status: 'waiting', error: undefined }
            : row,
        ),
      );
      if (queuedRows(value).length) announce(value);
      void pump(value);
    },
    clearAdded() {
      if (value.added.length) {
        value.added = [];
        changed(value);
      }
    },
  };
}

// ---- Identity tab: one cover picture ----
//
// Props kept small for the Identity tab: the entry, the page's busy flag, and
// what to do with the saved cover. The entry uses an uploaded cover at once
// when it has no other choice (the newest cover wins).
type CoverProps = {
  item: Item;
  busy: boolean;
  setBusy: (value: boolean) => void;
  onSaved: (item: Item, asset: Asset) => void;
  onError: (error: unknown) => void;
};
export default function CoverUpload({ item, busy, setBusy, onSaved, onError }: CoverProps) {
  const [file, setFile] = useState<File>();
  const fileRef = useRef<HTMLInputElement>(null);
  const [preview, setPreview] = useState('');
  // Kept after a failure that may have saved the cover, so the retry sends
  // the same request; `asset` is set once the cover is saved but the entry
  // has not been reloaded yet.
  const [pending, setPending] = useState<{ file: File; key: string; asset?: Asset }>();
  const [error, setError] = useState('');
  const problem = file && fileProblem(file, ['image']);
  useEffect(() => {
    if (!file) {
      setPreview('');
      return;
    }
    const url = URL.createObjectURL(file);
    setPreview(url);
    return () => URL.revokeObjectURL(url);
  }, [file]);
  const upload = useOperationScope(item.id);
  async function attach() {
    if (!file || problem) return;
    setBusy(true);
    setError('');
    let committed = !!pending?.asset;
    await upload.run(
      async (attempt) => {
        let submission = pending;
        if (!submission) {
          submission = { file, key: crypto.randomUUID() };
          setPending(submission);
        }
        const asset =
          submission.asset ||
          (await attempt.wait(
            uploadAsset({
              collection: item.collection_id,
              subject: { kind: 'item', id: item.id },
              kind: 'cover',
              visibility: 'shared',
              label: '',
              file: submission.file,
              key: submission.key,
              signal: attempt.signal,
            }),
          ));
        committed = true;
        submission = { ...submission, asset };
        setPending(submission);
        const refreshed = await attempt.wait(
          api<Item>(`/items/${encodeURIComponent(item.id)}`, { signal: attempt.signal }),
        );
        return { asset, item: refreshed };
      },
      {
        success: (result) => {
          onSaved(result.item, result.asset);
          setPending(undefined);
          setFile(undefined);
          if (fileRef.current) fileRef.current.value = '';
        },
        failure: (failure) => {
          // Only a refusal frees the key; anything else may have saved the cover.
          if (
            !committed &&
            isApiRequestError(failure) &&
            uploadRefused(failure.status, failure.code)
          )
            setPending(undefined);
          const shown = committed
            ? new Error(`Cover saved. Reloading the entry failed: ${requestErrorMessage(failure)}`)
            : isApiRequestError(failure) && stillSaving(failure.status, failure.code)
              ? new Error(STILL_SAVING_MESSAGE)
              : failure;
          setError(requestErrorMessage(shown));
          onError(shown);
        },
        settled: () => setBusy(false),
      },
    );
  }
  return (
    <form
      data-unsaved={!!file || !!pending}
      className="ledger-form asset-upload cover-upload"
      aria-label="Upload a cover"
      onSubmit={(event) => {
        event.preventDefault();
        void attach();
      }}
    >
      <label>
        Cover image
        <input
          ref={fileRef}
          type="file"
          disabled={busy || !!pending}
          accept={IMAGE_ACCEPT}
          onChange={(event) => {
            setFile(event.target.files?.[0]);
            setError('');
          }}
        />
      </label>
      <small>
        PNG, JPEG or WebP, up to {sizeText(MAX_ATTACHMENT_BYTES)}. The original is kept.
      </small>
      {file && preview && !problem && (
        <div className="asset-preview">
          <img src={preview} alt="Selected image preview" />
          <span>
            <strong>{file.name}</strong>
            <small>{sizeText(file.size)}</small>
          </span>
        </div>
      )}
      {problem && (
        <p className="notice error" role="alert">
          {problem}
        </p>
      )}
      {pending && !busy && (
        <p className="notice">
          {pending.asset
            ? 'The cover is saved. Reload the entry to see it.'
            : 'The last try may not have finished. Try again before choosing another picture.'}
        </p>
      )}
      {error && (
        <p className="notice error" role="alert">
          {error}
        </p>
      )}
      <div className="button-row">
        <button className="primary" disabled={busy || !file || !!problem}>
          {pending?.asset ? 'Reload the entry' : pending ? 'Try again' : 'Upload cover'}
        </button>
      </div>
    </form>
  );
}
