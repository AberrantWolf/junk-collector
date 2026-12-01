import type { components } from '../generated/api';

// An import is named by when and where its files came from ("Imported
// 3 Mar 2026 from server folder “music”"), never by a piece of its id.
// "Run this import again" reads "Imported again … from the saved
// originals", with where they first came from when known. The server
// leaves out where files came from for viewers and for files added without
// an import record; then the date alone names it.

type Capture = Pick<components['schemas']['PresentedCapture'], 'id' | 'created_at' | 'origin'>;
type First = components['schemas']['FirstImportSource'];

const dateText = (value: string) => {
  const date = new Date(value);
  return Number.isNaN(date.getTime())
    ? value.slice(0, 10)
    : date.toLocaleDateString(undefined, { dateStyle: 'medium' });
};
const folderText = (folder: string | null | undefined) =>
  folder ? `server folder “${folder}”` : 'a server folder';
const firstText = (first: First) =>
  first.kind === 'server_folder' ? `first from ${folderText(first.folder)}` : 'first uploaded';

export function importOrigin(capture: Capture): string {
  const origin = capture.origin;
  const day = dateText(capture.created_at);
  if (origin?.kind === 'saved_originals')
    return `Imported again ${day} from the saved originals${origin.first ? ` (${firstText(origin.first)})` : ''}`;
  if (origin?.kind === 'server_folder') return `Imported ${day} from ${folderText(origin.folder)}`;
  if (origin?.kind === 'upload') return `Imported ${day} by upload`;
  return `Imported ${day}`;
}

// Names for several imports of one entry. Two that would read the same
// (same day, same source) are told apart by their order.
export function importTitles(captures: Capture[]): Map<string, string> {
  const names = captures.map(importOrigin);
  const counts = new Map<string, number>();
  for (const name of names) counts.set(name, (counts.get(name) ?? 0) + 1);
  const seen = new Map<string, number>();
  return new Map(
    captures.map((capture, index) => {
      const name = names[index];
      if ((counts.get(name) ?? 0) < 2) return [capture.id, name];
      const n = (seen.get(name) ?? 0) + 1;
      seen.set(name, n);
      return [capture.id, `${name} (${n})`];
    }),
  );
}
