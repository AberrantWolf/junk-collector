import type { components } from '../generated/api';
import { importTitles } from '../shared/import-origin';

// What the Attachments tab decides, worked out without React or the network
// so model tests can check it (tests/attachments-model.mjs): which files can
// be attached, what a new attachment is called, what each one belongs to,
// and what a failed upload may change before it is sent again. Owned by
// chunk E5.

type Item = components['schemas']['PresentedItem'];
type Asset = components['schemas']['PresentedAsset'];
type Subject = components['schemas']['AssetSubject'];
type Visibility = components['schemas']['Visibility'];

// The server refuses a larger attachment (see MAX_ASSET_BYTES); checking
// first saves sending a large file only to have it turned away.
export const MAX_ATTACHMENT_BYTES = 20 * 1024 * 1024;
const IMAGE_TYPES: Record<string, string> = {
  'image/png': 'png',
  'image/jpeg': 'jpg',
  'image/webp': 'webp',
};
const DOCUMENT_TYPES: Record<string, string> = { 'application/pdf': 'pdf', 'text/plain': 'txt' };
const IMAGE_EXTENSIONS = ['png', 'jpg', 'jpeg', 'webp'];
const DOCUMENT_EXTENSIONS = ['pdf', 'txt'];
export const IMAGE_ACCEPT = [
  ...Object.keys(IMAGE_TYPES),
  ...IMAGE_EXTENSIONS.map((value) => '.' + value),
].join(',');
export const ATTACHMENT_ACCEPT = [
  IMAGE_ACCEPT,
  ...Object.keys(DOCUMENT_TYPES),
  ...DOCUMENT_EXTENSIONS.map((value) => '.' + value),
].join(',');

export type FileFacts = { name: string; size: number; type: string };
export type FileKind = 'image' | 'document';

const extension = (name: string) => {
  const dot = name.lastIndexOf('.');
  return dot > 0 ? name.slice(dot + 1).toLowerCase() : '';
};

// Browsers leave the type empty for some files, so the name's ending decides
// then.
export function fileKind(file: Pick<FileFacts, 'name' | 'type'>): FileKind | undefined {
  const type = file.type.split(';')[0].trim().toLowerCase();
  if (type in IMAGE_TYPES) return 'image';
  if (type in DOCUMENT_TYPES) return 'document';
  if (type && type !== 'application/octet-stream') return undefined;
  const ending = extension(file.name);
  if (IMAGE_EXTENSIONS.includes(ending)) return 'image';
  if (DOCUMENT_EXTENSIONS.includes(ending)) return 'document';
  return undefined;
}

// Sizes in the same units as the rest of the app (KiB, MiB).
export function sizeText(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KiB`;
  const mebibytes = bytes / (1024 * 1024);
  return `${Number.isInteger(mebibytes) ? mebibytes : mebibytes.toFixed(1)} MiB`;
}

// Why a file cannot be attached, or nothing when it can. `allowed` narrows
// the kinds, for example a cover takes pictures only.
export function fileProblem(
  file: FileFacts,
  allowed: FileKind[] = ['image', 'document'],
): string | undefined {
  const kind = fileKind(file);
  if (!kind || !allowed.includes(kind))
    return allowed.includes('document')
      ? `“${file.name}” is not a file type that can be attached. Use PNG, JPEG or WebP for pictures, and PDF or plain text for documents.`
      : `“${file.name}” is not a picture that can be used. Use PNG, JPEG or WebP.`;
  if (file.size === 0) return `“${file.name}” is empty.`;
  if (file.size > MAX_ATTACHMENT_BYTES)
    return `“${file.name}” is ${sizeText(file.size)}. Each file can be at most ${sizeText(MAX_ATTACHMENT_BYTES)}.`;
  return undefined;
}

// A new attachment is named after its file, without the ending.
export function labelFromName(name: string): string {
  const base = name.split(/[\\/]/).pop() || name;
  const dot = base.lastIndexOf('.');
  return (dot > 0 ? base.slice(0, dot) : base).trim() || base;
}

// The file name a download is saved under: the attachment's name with the
// ending its stored type needs, and nothing a file system would refuse.
export function downloadName(label: string, mediaType: string): string {
  const type = mediaType.split(';')[0].trim().toLowerCase();
  const ending = IMAGE_TYPES[type] || DOCUMENT_TYPES[type] || '';
  // Control characters and the ones file systems refuse become a dash.
  const cleaned = [...label]
    .map((character) =>
      character.charCodeAt(0) < 32 || '\\/:*?"<>|'.includes(character) ? '-' : character,
    )
    .join('')
    .replace(/^[\s.]+|[\s.]+$/g, '');
  const base = cleaned || (type in IMAGE_TYPES ? 'picture' : 'document');
  if (!ending) return base;
  const has = extension(base);
  return has === ending || (ending === 'jpg' && has === 'jpeg') ? base : `${base}.${ending}`;
}

// Pictures and documents shown on the Attachments tab. Covers belong to the
// Identity tab, which chooses and uploads them; removed attachments never
// reach the page.
export function attachmentGroups(item: Pick<Item, 'assets'>): {
  pictures: Asset[];
  documents: Asset[];
} {
  const live = item.assets.filter((asset) => !asset.archived);
  return {
    pictures: live.filter((asset) => asset.kind !== 'document' && asset.kind !== 'cover'),
    documents: live.filter((asset) => asset.kind === 'document'),
  };
}

// What a new attachment can belong to: the entry, or one of its copies or a
// part of a copy (a photo of a worn sleeve, a scan of disc 2).
export type SubjectChoice = {
  value: string;
  kind: 'item' | 'specimen' | 'component';
  id: string;
  label: string;
};
export function subjectChoices(item: Pick<Item, 'id' | 'specimens'>): SubjectChoice[] {
  const values: SubjectChoice[] = [
    { value: `item:${item.id}`, kind: 'item', id: item.id, label: 'This entry' },
  ];
  for (const [index, copy] of item.specimens.entries()) {
    values.push({
      value: `specimen:${copy.id}`,
      kind: 'specimen',
      id: copy.id,
      label: copyLabel(index, copy.label),
    });
    for (const part of copy.components)
      values.push({
        value: `component:${part.id}`,
        kind: 'component',
        id: part.id,
        label: `${copyLabel(index, copy.label)} · part ${part.position}${part.label ? ` (${part.label})` : ''}`,
      });
  }
  return values;
}
const copyLabel = (index: number, label: string) =>
  `Copy ${index + 1}${label ? ` (${label})` : ''}`;

// What an existing attachment belongs to, in words. An attachment can also
// sit on the release this entry is linked to, and then other entries linked
// to the same release show it too.
export function subjectLabel(
  item: Pick<Item, 'id' | 'specimens' | 'captures'>,
  subject: Subject,
): string {
  switch (subject.kind) {
    case 'item':
      return subject.item_id === item.id ? 'This entry' : 'Another entry';
    case 'work':
    case 'edition':
      return 'The linked release';
    case 'capture':
      return importTitles(item.captures).get(subject.capture_id) ?? 'An import';
    case 'specimen':
    case 'component': {
      const choice = subjectChoices(item).find(
        (value) =>
          value.id === (subject.kind === 'specimen' ? subject.specimen_id : subject.component_id),
      );
      return choice?.label || 'A copy';
    }
  }
}
export const sharedWithOtherEntries = (subject: Subject) =>
  subject.kind === 'work' || subject.kind === 'edition';

// One file waiting to be attached, being sent, or sent and failed.
// `key` is the request's idempotency key: sending the same request again
// with the same key gives back the attachment the first try made instead of
// a second copy. While a row keeps its key (`locked`), its choices cannot
// change, because a changed request under the same key is refused.
export type UploadStatus = 'ready' | 'waiting' | 'uploading' | 'failed';
export type UploadRow = {
  id: string;
  file: File;
  name: string;
  fileKind?: FileKind;
  kind: 'photo' | 'scan' | 'document';
  visibility: Visibility;
  subject: string;
  status: UploadStatus;
  problem?: string;
  error?: string;
  key?: string;
  locked: boolean;
};

export function stageFiles(files: File[], item: Pick<Item, 'id'>, id: () => string): UploadRow[] {
  return files.map((file) => {
    const kind = fileKind(file);
    // Documents are often receipts, so they start out for curators only;
    // pictures start out shared like the rest of the entry.
    return {
      id: id(),
      file,
      name: labelFromName(file.name),
      fileKind: kind,
      kind: kind === 'document' ? 'document' : 'photo',
      visibility: kind === 'document' ? 'curators' : 'shared',
      subject: `item:${item.id}`,
      status: 'ready',
      problem: fileProblem(file),
      locked: false,
    };
  });
}

export const canSend = (row: UploadRow) =>
  !row.problem && (row.status === 'ready' || row.status === 'failed');

// What one row asks the server to save. An emptied name falls back to the
// file's name, so no attachment is left without one.
export function uploadRequest(row: UploadRow): {
  subject: { kind: SubjectChoice['kind']; id: string };
  kind: UploadRow['kind'];
  visibility: Visibility;
  label: string;
} {
  const separator = row.subject.indexOf(':');
  return {
    subject: {
      kind: row.subject.slice(0, separator) as SubjectChoice['kind'],
      id: row.subject.slice(separator + 1),
    },
    kind: row.kind,
    visibility: row.visibility,
    label: row.name.trim() || labelFromName(row.file.name),
  };
}

// Whether the server looked at the request and turned it down, so nothing
// was saved and the request may change before it is tried again. Any other
// failure (no answer, a lost connection, a busy server) may have saved it, so
// the retry must be the same request under the same key.
//
// A 409 means one of three things. `command_in_progress` is the server still
// saving an earlier try under this very key: that try may yet succeed, so it
// is not a refusal. A changed version or a reused key with a different
// request is.
export function uploadRefused(status: number | undefined, code?: string): boolean {
  if (status === 409) return code !== 'command_in_progress';
  return status !== undefined && [400, 403, 404, 413, 422].includes(status);
}
// The server is still saving an earlier try under the same key; asking
// again shortly gives that try's answer.
export const stillSaving = (status: number | undefined, code?: string) =>
  status === 409 && code === 'command_in_progress';
export const STILL_SAVING_MESSAGE = 'The first try is still being saved. Try again in a moment.';

export function afterFailure(
  row: UploadRow,
  failure: { status?: number; code?: string },
  message: string,
): UploadRow {
  return uploadRefused(failure.status, failure.code)
    ? { ...row, status: 'failed', error: message, key: undefined, locked: false }
    : {
        ...row,
        status: 'failed',
        error: stillSaving(failure.status, failure.code) ? STILL_SAVING_MESSAGE : message,
        locked: true,
      };
}

// What the app's upload bar says about one entry's files: while sending,
// how many are on their way; once stopped, how many were not added and why,
// so the label and the reason always count the same files.
export function uploadBarLabel(files: number, title: string): string {
  return `${files === 1 ? '1 attachment' : `${files} attachments`} for “${title}”`;
}
export function stoppedUpload(
  failed: Pick<UploadRow, 'error'>[],
  title: string,
): { label: string; reason: string } {
  const reason =
    failed.length === 1
      ? `${failed[0].error} Open the entry's Attachments tab to try again.`
      : `${failed.length} files were not added. Open the entry's Attachments tab to try again.`;
  return { label: uploadBarLabel(failed.length, title), reason };
}

// The request that deletes one attachment for good, stored file and all. It
// names the attachment and the version the person looked at, so a changed
// or different one is refused.
export function deleteRequest(
  collection: string,
  asset: Pick<Asset, 'id' | 'revision'>,
): { path: string; body: string } {
  return {
    path: `/collections/${encodeURIComponent(collection)}/assets/${encodeURIComponent(asset.id)}/purge`,
    body: JSON.stringify({ expected_revision: asset.revision }),
  };
}
