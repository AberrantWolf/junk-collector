import {
  api,
  requestErrorMessage,
  startUpload,
  updateUpload,
  finishUpload,
  failUpload,
} from '@collector/runtime';
import { uploadPackage, type UploadProgress } from './package-upload';
import { name, type Member, type S, type Session } from './add-model';
import { someNames } from './add-after-import-model';

// Browser uploads started on Add. They live outside the page, so they keep
// running when the person moves elsewhere; uploads.ts lists them for the
// upload bar. Owned by chunk A4.
export const transfers = new Map<
  string,
  { controller: AbortController; progress?: UploadProgress; error?: string; running: boolean }
>();
export const originalFiles = new Map<string, File[]>();
window.addEventListener('collector-api-identity-changed', (event) => {
  const user = (event as CustomEvent<{ userId?: string }>).detail.userId;
  for (const [key, task] of transfers)
    if (!user || !key.startsWith(user + ':')) task.controller.abort();
});
// What the upload bar calls an upload: the folders it sends.
export function uploadLabel(folders: readonly string[]) {
  return folders.length ? someNames(folders, 1) : '';
}
export async function transferBatch(user: string, id: string, files: File[], label = '') {
  const key = user + ':' + id;
  if (transfers.get(key)?.running) return;
  const task = {
    controller: new AbortController(),
    running: true,
    progress: undefined as UploadProgress | undefined,
    error: undefined as string | undefined,
  };
  transfers.set(key, task);
  const signal = task.controller.signal;
  // The shared upload registry keeps the transfer visible on every page and
  // makes leaving the site or signing out ask first.
  startUpload(key, label || (files.length === 1 ? '1 file' : `${files.length} files`), id);
  try {
    let cursor: string | null = null;
    let lastPosition = -1;
    for (;;) {
      signal.throwIfAborted();
      const page: { items: Member[]; next_cursor: string | null } = await api<{
        items: Member[];
        next_cursor: string | null;
      }>(`/intakes/${id}/members?limit=32${cursor ? '&cursor=' + cursor : ''}`, { signal });
      let waiting = false;
      for (const member of page.items) {
        if (!member.import_id && !member.error) {
          waiting = true;
          break;
        }
        lastPosition = member.position;
        if (!member.import_id || member.plan.source.kind !== 'browser') continue;
        const detail = await api<S['IngestDetail']>(`/ingests/${member.import_id}`, { signal });
        if (detail.summary.permissions.can_resume_upload) {
          const names = new Set(detail.import.files.map((f) => f.name));
          await uploadPackage(
            detail.import,
            files.filter((f) => names.has(name(f))),
            true,
            signal,
            (p) => {
              task.progress = p;
              updateUpload(key, p.completed, p.total);
            },
            () => {},
          );
          task.progress = undefined;
        }
      }
      if (!waiting && page.next_cursor) {
        cursor = page.next_cursor;
        continue;
      }
      const session = await api<Session>(`/intakes/${id}`, { signal });
      if (!waiting && lastPosition + 1 >= session.package_count) break;
      if (['cancelled', 'cancelling'].includes(session.state)) break;
      cursor = lastPosition >= 0 ? String(lastPosition) : null;
      await new Promise((resolve) => setTimeout(resolve, 1000));
    }
  } catch (e) {
    if (!signal.aborted) task.error = requestErrorMessage(e);
  } finally {
    task.running = false;
    task.progress = undefined;
    // A failed upload stays in the list with its reason until dismissed or
    // resumed; a finished or cancelled one leaves it.
    if (task.error) failUpload(key, task.error);
    else finishUpload(key);
  }
}
