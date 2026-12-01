// Browser uploads that keep running while the person moves between pages.
// The Add page registers each transfer here; the upload bar shows them on
// every page, and leaving the site or signing out asks first while any run.
// An upload that stops with an error stays listed, with the reason, until the
// person dismisses it or starts it again, so it never disappears unnoticed.
// Lazily loaded files reach this through '@collector/runtime'.

// `label` names what is sent ("5 files"); `importId` is the import it feeds.
// `failed` is set once the upload has stopped with an error. `entryId` is set
// instead of an import for files sent to an entry's Attachments tab.
export type UploadState = {
  key: string;
  label: string;
  importId: string;
  sent: number;
  total: number;
  failed?: string;
  entryId?: string;
};
const uploads = new Map<string, UploadState>();
const listeners = new Set<() => void>();
let snapshot: UploadState[] = [];
function changed() {
  snapshot = [...uploads.values()];
  for (const listener of listeners) listener();
}

export function startUpload(
  key: string,
  label: string,
  importId: string,
  target?: { entryId: string },
) {
  uploads.set(key, { key, label, importId, sent: 0, total: 0, ...target });
  changed();
}
export function updateUpload(key: string, sent: number, total: number) {
  const upload = uploads.get(key);
  if (!upload || upload.failed) return;
  uploads.set(key, { ...upload, sent, total });
  changed();
}
// The upload finished, or the person cancelled it.
export function finishUpload(key: string) {
  if (uploads.delete(key)) changed();
}
// The upload stopped with an error; it stays listed with `reason`.
export function failUpload(key: string, reason: string) {
  const upload = uploads.get(key);
  if (!upload) return;
  uploads.set(key, { ...upload, failed: reason });
  changed();
}
export function dismissUpload(key: string) {
  finishUpload(key);
}
export function runningUploads(): UploadState[] {
  return snapshot;
}
// Whether any upload is still sending (stopped ones have nothing left to lose).
export function uploadsRunning(): boolean {
  return snapshot.some((upload) => !upload.failed);
}
export function subscribeUploads(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
