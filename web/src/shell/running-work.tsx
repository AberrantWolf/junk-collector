import { useEffect, useState, api, isApiRequestError } from '../shared/runtime';
import type { components } from '../generated/api';

// The line at the foot of the sidebar that appears while the signed-in
// person's own work runs: imports in progress (one per folder, as the person
// counts them) and batches
// such as making extra formats. It polls slowly, pauses while the tab is
// hidden, and disappears when a read fails rather than show old news.

type S = components['schemas'];
export type RunningWork = {
  imports: number;
  more: boolean;
  batches: Partial<Record<S['BulkLibraryKind'], number>>;
};
const batchNames: Record<S['BulkLibraryKind'], string> = {
  music_preparation: 'Making extra formats',
  metadata: 'Looking up metadata',
  accurate_rip: 'Checking CDs with AccurateRip',
};

// An import counts as running only while the server is doing work for it.
// One waiting for a decision, or staged with an upload that stopped or was
// abandoned, is not running: it needs the person (Review lists it), and the
// upload bar shows an upload this browser is still sending.
export function progressingImports(items: Pick<S['IngestSummary'], 'phase' | 'work'>[]): number {
  return items.filter((ingest) => ingest.phase !== 'awaiting_review' && ingest.work.length > 0)
    .length;
}

export function runningLabel(work: RunningWork): string {
  const parts: string[] = [];
  if (work.imports)
    parts.push(
      `You have ${work.imports}${work.more ? '+' : ''} ${work.imports === 1 && !work.more ? 'import' : 'imports'} running`,
    );
  for (const [kind, count] of Object.entries(work.batches) as [S['BulkLibraryKind'], number][])
    if (count) parts.push(batchNames[kind]);
  return parts.join(' · ');
}

export function useRunningWork({
  enabled,
  collection,
  refresh,
  onSessionExpired,
}: {
  enabled: boolean;
  collection: string;
  refresh: number;
  onSessionExpired: () => void;
}) {
  const [running, setRunning] = useState<RunningWork>();
  useEffect(() => {
    if (!enabled) {
      setRunning(undefined);
      return;
    }
    let controller: AbortController | undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const scope = collection ? `&collection_id=${collection}` : '';
    async function load() {
      controller = new AbortController();
      const signal = controller.signal;
      try {
        const [ingests, batches] = await Promise.all([
          api<S['Page_IngestSummary']>(`/ingests?status=active&limit=50${scope}`, { signal }),
          api<{ items: S['BulkLibrarySummary'][] }>(`/bulk-library?active=true&limit=50${scope}`, {
            signal,
          }),
        ]);
        if (signal.aborted) return;
        const imports = progressingImports(ingests.items);
        const counts: RunningWork['batches'] = {};
        for (const batch of batches.items) counts[batch.kind] = (counts[batch.kind] || 0) + 1;
        const next: RunningWork = {
          imports,
          more: !!ingests.next_cursor && imports > 0,
          batches: counts,
        };
        const empty = !imports && !batches.items.length;
        setRunning((current) =>
          empty
            ? undefined
            : current && JSON.stringify(current) === JSON.stringify(next)
              ? current
              : next,
        );
      } catch (error) {
        if (signal.aborted) return;
        setRunning(undefined);
        if (isApiRequestError(error) && error.code === 'unauthenticated') {
          onSessionExpired();
          return;
        }
      }
      if (!signal.aborted && document.visibilityState === 'visible')
        timer = setTimeout(() => void load(), 10000);
    }
    function visibility() {
      clearTimeout(timer);
      controller?.abort();
      if (document.visibilityState === 'visible') void load();
    }
    document.addEventListener('visibilitychange', visibility);
    if (document.visibilityState === 'visible') void load();
    return () => {
      document.removeEventListener('visibilitychange', visibility);
      controller?.abort();
      clearTimeout(timer);
    };
  }, [enabled, collection, refresh]);
  return running;
}
