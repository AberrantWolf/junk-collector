import { api } from '@collector/runtime';
import type { components } from '../generated/api';
import type { ActingFix } from '../entry/entry-problems';

// Doing a fix that the entry page's problem strip and Review's rows both
// offer, so the two act the same way. entry-problems.ts decides which fix a
// way out is; this sends it. Confirming first is the caller's part
// (fixConfirmation), so the question is asked where the button is.

type S = components['schemas'];
type Review = S['MetadataReviewView'];
type Job = S['JobView'];
type Ingest = S['IngestDetail'];
type Reason = Pick<S['ReviewReasonView'], 'code'>;
const finished = new Set<Job['state']>(['completed', 'failed', 'cancelled']);

// Follows a background job until it ends. The jobs indicator is told when
// it starts and ends.
async function followJob(id: string, signal: AbortSignal): Promise<Job> {
  window.dispatchEvent(new Event('collector-jobs-updated'));
  for (;;) {
    const job = await api<Job>(`/jobs/${id}`, { signal });
    if (finished.has(job.state)) {
      window.dispatchEvent(new Event('collector-jobs-updated'));
      return job;
    }
    await new Promise((resolve) => setTimeout(resolve, 1500));
    signal.throwIfAborted();
  }
}

// Performs one fix. `item` is the entry (absent for an import that never
// became one); `review` is the entry's review the person saw, read afresh
// when absent. Resolves with a sentence when the fix ran but did not settle
// the reason, such as a check that still finds a difference; throws when it
// failed. `onChecking` says while a check of the files runs.
export async function performFix(
  fix: ActingFix,
  reason: Reason,
  {
    item,
    review,
    signal,
    onChecking,
  }: {
    item?: string;
    review?: Review;
    signal?: AbortSignal;
    onChecking?: (running: boolean) => void;
  },
): Promise<string | undefined> {
  if (fix.kind === 'retry' && fix.import) {
    await api(`/ingests/${fix.import}/retry`, {
      method: 'POST',
      body: JSON.stringify({ job_id: fix.job ?? null }),
      signal,
    });
    return;
  }
  if (fix.kind === 'retry') {
    await api(`/jobs/${fix.job}/retry`, { method: 'POST', signal });
    window.dispatchEvent(new Event('collector-jobs-updated'));
    return;
  }
  if (fix.kind === 'dismiss') {
    await api(`/jobs/${fix.job}/dismiss`, { method: 'POST', signal });
    window.dispatchEvent(new Event('collector-jobs-updated'));
    return;
  }
  if (fix.kind === 'discard') {
    const detail = await api<Ingest>(`/ingests/${fix.import}`, { signal });
    await api(`/ingests/${fix.import}/discard`, {
      method: 'POST',
      body: JSON.stringify({ expected_revision: detail.import.revision }),
      signal,
    });
    return;
  }
  if (!item) throw new Error('This fix needs an entry.');
  if (fix.kind === 'accept') {
    const current = review ?? (await api<Review>(`/items/${item}/metadata`, { signal }));
    await api<Review>(`/items/${item}/metadata`, {
      method: 'PUT',
      body: JSON.stringify({
        expected_revision: current.revision,
        change: { change: 'accept_review', reason: reason.code, state: current.review_state },
      }),
      signal,
    });
    return;
  }
  // Checking the saved files runs in the background; this follows it.
  const { job_id } = await api<{ job_id: string }>(`/items/${item}/verify`, {
    method: 'POST',
    signal,
  });
  onChecking?.(true);
  let job: Job;
  try {
    job = await followJob(job_id, signal ?? new AbortController().signal);
  } finally {
    onChecking?.(false);
  }
  if (job.state !== 'completed')
    return job.state === 'cancelled'
      ? 'The check of the files was cancelled.'
      : `The check of the files failed: ${job.error || job.limitation || 'no reason given'}.`;
  const fresh = await api<Review>(`/items/${item}/metadata`, { signal });
  if (fresh.review_reasons.some((value) => value.code === reason.code))
    return 'Checked again: a saved file still doesn’t match what was imported.';
  return;
}
