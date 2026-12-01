import { useState } from '@collector/runtime';

// Alerts from background reads: a list that reads itself again every few
// seconds, a count, a status. Each read has a name. When it fails, its error
// shows; when that same read later succeeds, its error goes away on its own,
// so one failed poll doesn't leave a red line on the page for good. Errors
// from something the person did (a button they pressed) are kept elsewhere
// and are never cleared by a read.
//
// Holds no state of its own outside React, so a lazily loaded page may
// bundle its own copy.

export type ReadFailures = ReadonlyMap<string, string>;

// The failures after `read` failed with `message`. The same map when nothing
// changed, so React does not draw again.
export function readFailed(failures: ReadFailures, read: string, message: string): ReadFailures {
  if (failures.get(read) === message) return failures;
  const next = new Map(failures);
  next.set(read, message);
  return next;
}

// The failures after `read` succeeded: its own error is dropped, others stay.
export function readSucceeded(failures: ReadFailures, read: string): ReadFailures {
  if (!failures.has(read)) return failures;
  const next = new Map(failures);
  next.delete(read);
  return next;
}

// The alert to show: each distinct message once, in the order they failed.
// Empty when every read is fine.
export function readAlert(failures: ReadFailures): string {
  return [...new Set(failures.values())].join(' ');
}

export function useReadAlerts() {
  const [failures, setFailures] = useState<ReadFailures>(() => new Map());
  return {
    alert: readAlert(failures),
    failed: (read: string, message: string) =>
      setFailures((current) => readFailed(current, read, message)),
    succeeded: (read: string) => setFailures((current) => readSucceeded(current, read)),
  };
}
