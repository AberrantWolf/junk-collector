import { useRef, useState, api, isApiRequestError, requestErrorMessage } from '@collector/runtime';
import type { components } from '../generated/api';

// Renaming a collection, shared by both forms that do it: Settings → This
// collection → General and Settings → Server → Collections. Both send the
// same request and explain the same refusals.

type Managed = components['schemas']['ManagedCollection'];

// `onStale` runs when what the form was based on is out of date (someone
// else renamed it, it was deleted, or your role changed), so the caller
// reads the collection again.
export function useRenameCollection({
  id,
  revision,
  onStale,
  onSessionExpired,
}: {
  id: string;
  revision: number;
  onStale: () => void;
  onSessionExpired: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  // One key per exact request, so sending the same rename again after a lost
  // answer gets the first answer instead of a conflict.
  const request = useRef<{ body: string; key: string } | undefined>(undefined);
  // The renamed collection, or undefined when it was refused (the reason is
  // in `error`).
  async function rename(name: string): Promise<Managed | undefined> {
    const body = JSON.stringify({ expected_revision: revision, name: name.trim() });
    if (request.current?.body !== body) request.current = { body, key: crypto.randomUUID() };
    setBusy(true);
    setError('');
    try {
      const renamed = await api<Managed>(`/collections/${id}/name`, {
        method: 'PUT',
        headers: { 'Idempotency-Key': request.current.key },
        body,
        operation: 'Rename collection',
      });
      request.current = undefined;
      return renamed;
    } catch (failure) {
      if (isApiRequestError(failure) && failure.code === 'unauthenticated') {
        onSessionExpired();
        return undefined;
      }
      if (isApiRequestError(failure) && failure.code === 'revision_conflict') {
        setError(
          'Someone else changed this collection while you were renaming it. Check the name you typed and save again.',
        );
        onStale();
      } else if (isApiRequestError(failure) && ['forbidden', 'not_found'].includes(failure.code)) {
        setError(
          'You can’t rename this collection any more. It may have been deleted, or your role changed.',
        );
        onStale();
      } else
        setError(requestErrorMessage(failure, 'Only an Owner of this collection can rename it.'));
      return undefined;
    } finally {
      setBusy(false);
    }
  }
  return { rename, busy, error, clearError: () => setError('') };
}
