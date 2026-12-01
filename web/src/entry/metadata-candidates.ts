// Which background lookup the match panel reattaches to after a reload.
// metadata-review.tsx renders the panel; nothing here touches the page.
import type { components } from '../generated/api';

type Resolution = components['schemas']['MetadataResolutionView'];

// After a reload, the panel follows a lookup still running, or else offers a
// retry for the newest lookup if it can be retried and wasn't dismissed.
export function resumableLookup(
  values: readonly Resolution[],
  dismissed: ReadonlySet<string>,
): Resolution | undefined {
  const running = new Set(['queued', 'running', 'cancel_requested']);
  return (
    values.find((value) => running.has(value.job.state)) ??
    values.slice(0, 1).find((value) => value.job.retryable && !dismissed.has(value.job.id))
  );
}
