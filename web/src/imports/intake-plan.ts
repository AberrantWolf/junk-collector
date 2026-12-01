// Rules for starting an import: how packages are sent in batches and how a
// folder's layout is guessed. library-imports.tsx holds the state and sends
// requests.

// The server accepts at most 64 packages, 10,000 files or 12 MiB of request
// per /intakes/{id}/members call.
export const intakeBatchLimits = { packages: 64, files: 10000, bytes: 12 * 1024 * 1024 };

// Splits packages from `resumeFrom` on into request batches. A package that is
// over a limit on its own still goes alone, so the split always moves on.
export function intakeBatches<T>(
  packages: readonly T[],
  resumeFrom: number,
  measure: (entry: T) => { files: number; bytes: number },
  limits = intakeBatchLimits,
): { start: number; end: number }[] {
  const batches: { start: number; end: number }[] = [];
  for (let start = resumeFrom; start < packages.length; ) {
    let end = start,
      files = 0,
      bytes = 0;
    while (end < packages.length && end - start < limits.packages) {
      const size = measure(packages[end]);
      if (end > start && (files + size.files > limits.files || bytes + size.bytes > limits.bytes))
        break;
      files += size.files;
      bytes += size.bytes;
      end++;
    }
    batches.push({ start, end });
    start = end;
  }
  return batches;
}

// Whether a chosen folder is one album rather than a folder of albums: audio
// directly inside it, or inside a format folder (FLAC, WAV, MP3) or a disc
// folder (Disc 1, CD-2) one level down.
export function albumRoot(relativePaths: readonly string[]): boolean {
  return relativePaths.some((path) => {
    const parts = path.split('/');
    if (!/\.(flac|wav|mp3)$/i.test(parts.at(-1) || '')) return false;
    return parts.length === 2 || /^(?:flac|wav|mp3|(?:disc|cd)[ _-]*[0-9]+)$/i.test(parts[1] || '');
  });
}
