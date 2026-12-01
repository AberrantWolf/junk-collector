import { bytes } from '../shared/work-progress';

// The end of a sentence saying what a permanent deletion did: the space it
// freed, or, when a clean-up step after it failed, that the server finishes
// the rest. It retries that in the background soon after, then less often
// while it keeps failing, and again at every start.
export function afterDeleting(result: { freed?: number; later?: boolean }) {
  return result.later
    ? '. Some clean-up is still to do; the server keeps trying to finish it in the background.'
    : ` and freed ${bytes(result.freed ?? 0)}.`;
}
