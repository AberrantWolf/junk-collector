// The shell's read of the one collection the address names, kept apart from
// React so the rules can be tested. The collection list holds only its first
// page and can fail to load, so a page that needs this collection's type
// (Add) waits on this read, not on the list.
//
// A read starts when the address names a collection the list doesn't show,
// once the list has answered or failed: the read doesn't need the list. It
// either finds the collection or fails with a sentence to show. Retry asks
// again with a new attempt number, so a fresh request (and api()'s own tries)
// runs even after an earlier read used them all up.
export type SelectedRead = {
  status: 'idle' | 'loading' | 'found' | 'failed';
  error: string;
  attempt: number;
};
export type SelectedReadEvent =
  | { kind: 'reset' }
  | { kind: 'start' }
  | { kind: 'found' }
  | { kind: 'failed'; error: string }
  | { kind: 'retry' };

export const idleRead: SelectedRead = { status: 'idle', error: '', attempt: 0 };

export function selectedRead(state: SelectedRead, event: SelectedReadEvent): SelectedRead {
  switch (event.kind) {
    case 'reset':
      return { ...idleRead, attempt: state.attempt };
    case 'start':
      return { status: 'loading', error: '', attempt: state.attempt };
    case 'found':
      return { status: 'found', error: '', attempt: state.attempt };
    case 'failed':
      return { status: 'failed', error: event.error, attempt: state.attempt };
    // Only a failed read is tried again; one already running or done is left alone.
    case 'retry':
      return state.status === 'failed'
        ? { status: 'loading', error: '', attempt: state.attempt + 1 }
        : state;
  }
}

// Whether to read the collection on its own: the address names one, the
// list doesn't show it, and the list has answered or failed.
export function readsSelected({
  collection,
  known,
  listSettled,
}: {
  collection: string;
  known: boolean;
  listSettled: boolean;
}): boolean {
  return !!collection && !known && listSettled;
}

// Whether the shell shows a failed read's notice. Only while the collection
// is still unknown: once the list (or an earlier read) has it, a later read
// that fails, such as one started when a sidebar search left it out of the
// list, changes nothing the page needs. Add shows its own (collectionWait).
export function showsReadFailure(
  read: Pick<SelectedRead, 'status'>,
  collectionKnown: boolean,
): boolean {
  return read.status === 'failed' && !collectionKnown;
}

// What a page that needs the collection's type shows while it waits:
// nothing once the type is known, the read's failure with a way to retry,
// or a loading line.
export type CollectionWait =
  | { kind: 'ready' }
  | { kind: 'loading' }
  | { kind: 'failed'; error: string };
export function collectionWait(
  typeKnown: boolean,
  read: Pick<SelectedRead, 'status' | 'error'>,
): CollectionWait {
  if (typeKnown) return { kind: 'ready' };
  if (read.status === 'failed') return { kind: 'failed', error: read.error };
  return { kind: 'loading' };
}
