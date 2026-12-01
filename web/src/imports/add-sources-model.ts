import type { components } from '../generated/api';

// Plain rules for the sources on the Add page, kept apart from React so they
// can be tested: which source is showing, reading a drop of folders or files,
// and the purchase details a receipt fills in. Owned by chunk A3.

type DigitalPurchase = components['schemas']['DigitalPurchase'];
type PurchaseOrder = components['schemas']['PurchaseOrder'];

// Where Add takes things from. The address keeps the choice in `?tab=`, so
// Back and a shared link land on the same source.
export type SourceChoice = 'computer' | 'server' | 'receipts' | 'record';

// Whether Add treats a chosen folder as music: it then asks how the folder is
// laid out and sends it as a folder of albums. A check already made answers
// from its own plans; before that, the collection's type answers. While the
// collection the page is for is not known yet (the shell is still loading
// it), the answer is undefined and the pickers wait: guessing "not music"
// would send a folder of albums as one album. `typeAsks` says whether a
// collection's type asks (the type registry's `add.asksFolderLayout`).
export function folderLayoutAsked<C>(
  plans: readonly { music_actions_available?: boolean }[],
  collection: string,
  current: C | undefined,
  typeAsks: (collection: C | undefined) => boolean,
): boolean | undefined {
  if (plans.length) return plans.every((plan) => plan.music_actions_available === true);
  if (collection && !current) return undefined;
  return typeAsks(current);
}
export const sourceChoices: readonly SourceChoice[] = ['computer', 'server', 'receipts', 'record'];
// With no choice in the address, a saved check from a server folder reopens
// on Server folder; anything else opens on This computer. Adding files to one
// entry offers only the two file sources.
export function sourceChoice(
  tab: string,
  draftSource: 'browser' | 'inbox',
  attaching = false,
): SourceChoice {
  const fallback = draftSource === 'inbox' ? 'server' : 'computer';
  if (!(sourceChoices as readonly string[]).includes(tab)) return fallback;
  return attaching && (tab === 'receipts' || tab === 'record') ? fallback : (tab as SourceChoice);
}

// A receipt whose files the person is adding. `purchase` is what it fills in
// as the purchase details of the folders in the check, or null when the
// receipt is not for a download. `order` (as the person last saw or corrected
// it) and `revision` are what recording it on the new entry sends, once the
// import has made that entry (add-after-import-model.ts).
export type ReceiptFiles = {
  id: string;
  title: string;
  store: string;
  purchase: DigitalPurchase | null;
  order: PurchaseOrder;
  revision: number;
  collection: string;
};

const pad = (value: number) => String(value).padStart(2, '0');
// A download's receipt gives the store, the day the email arrived (in the
// person's own time zone) and the order reference. A receipt carries no price
// or store link, so those stay empty. Receipts for physical things give
// nothing: their purchase belongs to the physical copy, not to the files.
// A cancelled or refunded order fills in nothing either: its date is the
// cancellation's, and there may be nothing bought.
export function receiptPurchase(
  order: Pick<PurchaseOrder, 'format' | 'status' | 'order_reference' | 'observed_at'>,
  store: string,
): DigitalPurchase | null {
  if (order.format !== 'digital' || order.status === 'cancelled' || order.status === 'refunded')
    return null;
  const seen = new Date(order.observed_at);
  const date = Number.isNaN(seen.getTime())
    ? null
    : `${seen.getFullYear()}-${pad(seen.getMonth() + 1)}-${pad(seen.getDate())}`;
  return {
    store: store.trim() || null,
    date,
    order_reference: order.order_reference.trim() || null,
    source_url: null,
    cost: null,
  };
}

// The parts of the browser's dropped-file entries that reading a drop uses,
// so tests can stand in for them.
export type DropFile = {
  isFile: true;
  isDirectory: false;
  fullPath: string;
  file(done: (file: File) => void, fail: (error: unknown) => void): void;
};
export type DropFolder = {
  isFile: false;
  isDirectory: true;
  fullPath: string;
  createReader(): {
    readEntries(done: (entries: DropEntry[]) => void, fail: (error: unknown) => void): void;
  };
};
export type DropEntry = DropFile | DropFolder;
export type Dropped = { files: File[]; folder: boolean } | { error: string };

export const fileLimit = 100000;
const tooMany = `Too many files (limit ${fileLimit.toLocaleString('en')}). Split the folder into several imports.`;

// Reads everything dropped on the drop area. Dropped folders are walked to the
// bottom and each file gets its path from the dropped folder down, the same
// path the folder picker gives, so a dropped folder and a chosen folder make
// the same check. Loose files are one folder's files, as with "Choose files".
// A drop holding both folders and loose files is refused rather than guessed.
// When the browser gives no entries at all (a drop made by a script, or a
// browser without folder support), the dropped files are taken as loose files.
export async function readDrop(
  entries: readonly (DropEntry | null)[],
  limit = fileLimit,
  loose: readonly File[] = [],
): Promise<Dropped> {
  if (entries.length && entries.every((entry) => !entry) && loose.length)
    return loose.length > limit ? { error: tooMany } : { files: [...loose], folder: false };
  if (entries.some((entry) => !entry))
    return {
      error:
        'This browser could not read what was dropped. Use Choose folders or Choose files instead.',
    };
  const list = entries as DropEntry[];
  if (!list.length)
    return { error: 'Nothing was dropped. Drop folders or files from your computer.' };
  const folders = list.some((entry) => entry.isDirectory);
  if (folders && list.some((entry) => entry.isFile))
    return { error: 'Drop folders, or the files of one folder, but not both at once.' };
  // Each file's path starts at its dropped folder's name, so two dropped
  // folders with one name (say two "Disc 1" folders from a search) would merge
  // into one. Refuse instead; case is ignored, as on most computers' disks.
  const seen = new Map<string, string>();
  for (const entry of list) {
    const name = entry.fullPath.replace(/\/+$/, '').split('/').pop() || entry.fullPath;
    const key = name.toLocaleLowerCase();
    if (seen.has(key))
      return {
        error: `Two dropped ${folders ? 'folders' : 'files'} are both called “${name}”. Drop them one at a time, or rename one first.`,
      };
    seen.set(key, name);
  }
  const files: File[] = [];
  async function walk(entry: DropEntry): Promise<void> {
    if (entry.isFile) {
      const file = await new Promise<File>((done, fail) => entry.file(done, fail));
      if (files.length >= limit) throw new RangeError(tooMany);
      files.push(folders ? withPath(file, entry.fullPath.replace(/^\/+/, '')) : file);
      return;
    }
    // A folder's reader hands out its contents a batch at a time (Chrome gives
    // 100), and an empty batch means the end.
    const reader = entry.createReader();
    for (;;) {
      const batch = await new Promise<DropEntry[]>((done, fail) => reader.readEntries(done, fail));
      if (!batch.length) return;
      for (const child of batch) await walk(child);
    }
  }
  try {
    for (const entry of list) await walk(entry);
  } catch (error) {
    if (error instanceof RangeError) return { error: error.message };
    throw error;
  }
  if (!files.length)
    return {
      error: folders
        ? 'The dropped folders hold no files.'
        : 'Nothing was dropped. Drop folders or files from your computer.',
    };
  return { files, folder: folders };
}

// The folder picker sets `webkitRelativePath`; a dropped file has none, so
// give it the same path.
function withPath(file: File, path: string): File {
  Object.defineProperty(file, 'webkitRelativePath', { value: path, configurable: true });
  return file;
}

// Switching the check to another collection (the album-type chooser): what can be taken to the
// other collection, where it is checked again.
// - `inbox`: the server folders not skipped, from the same server folder;
// - `files`: the files chosen on this computer, all of them (they are
//   sorted into folders again there);
// - `reselect`: the check came back from a saved draft (after a reload or a
//   later visit), so the browser no longer holds the files; they must be
//   chosen again here first;
// - `nothing`: every server folder is skipped.
type CarrySource = {
  skipped?: boolean;
  package: { source: { kind: string; label?: string | null; package_name: string } };
};
export type Carry<F> =
  | { kind: 'inbox'; label: string; names: string[] }
  | { kind: 'files'; files: F[]; folder: boolean }
  | { kind: 'reselect' }
  | { kind: 'nothing' };
export function carryCheck<F extends { webkitRelativePath: string }>(
  packages: readonly CarrySource[],
  files: readonly F[],
): Carry<F> {
  if (packages.length && packages.every((entry) => entry.package.source.kind === 'inbox')) {
    const kept = packages.filter((entry) => !entry.skipped);
    return kept.length
      ? {
          kind: 'inbox',
          label: kept[0].package.source.label ?? '',
          names: kept.map((entry) => entry.package.source.package_name),
        }
      : { kind: 'nothing' };
  }
  if (!files.length) return { kind: 'reselect' };
  return {
    kind: 'files',
    files: [...files],
    folder: files.some((file) => !!file.webkitRelativePath),
  };
}

// A hand-over waits only a few minutes: one the new page never took (it
// couldn't load the collection, say) must not run when Add is opened there
// much later.
export const carryKeptMs = 5 * 60 * 1000;
export function freshCarry<T>(
  entry: { value: T; at: number } | undefined,
  now: number,
): T | undefined {
  return entry && now - entry.at <= carryKeptMs ? entry.value : undefined;
}

// What the server folder list says while it has no rows. Until the listing
// for the current folder and search has answered, it is still loading: an
// empty folder or no match is said only once the server said so.
export type FolderListNotice = 'loading' | 'empty' | 'no_match' | null;
export function folderListNotice({
  answered,
  failed,
  count,
  query,
}: {
  answered: boolean;
  failed: boolean;
  count: number;
  query: string;
}): FolderListNotice {
  if (failed || count > 0) return null;
  if (!answered) return 'loading';
  return query ? 'no_match' : 'empty';
}
