export { queueDigitalAlbum } from '../player/digital-submissions';
import {
  AuthenticationCoordinator,
  type AuthenticationHandler,
  type AuthenticationIdentity,
} from './authentication-coordinator';
import React, { useEffect, useRef, useState, useId } from 'react';

export { React as default, useState, useEffect, useRef, useId };

export class ApiRequestError extends Error {
  readonly status: number;
  readonly code: string;
  // What the app was doing, for logs and tests. Never shown to a person:
  // the message alone is what the server said.
  readonly operation?: string;
  constructor(status: number, code: string, message: string, operation?: string) {
    super(message);
    this.name = 'ApiRequestError';
    this.status = status;
    this.code = code;
    this.operation = operation;
  }
}

export function isApiRequestError(error: unknown): error is ApiRequestError {
  return error instanceof ApiRequestError;
}

// `forbiddenMessage` is the caller's own sentence for a refusal.
// `notFoundMessage` is for "not found". Someone who lost their role in a
// collection gets that answer, the same as for something deleted, so the
// server can't reveal which ids exist. Callers whose sentence is about lost
// access pass it for both. A sentence about needing a role is never used
// for "not found": then the page says plainly that the thing is gone.
export const goneMessage =
  'It isn’t there any more. It may have been deleted; reload to see what is there now.';
export function requestErrorMessage(
  error: unknown,
  forbiddenMessage?: string,
  notFoundMessage?: string,
): string {
  if (isApiRequestError(error) && error.code === 'forbidden' && forbiddenMessage)
    return forbiddenMessage;
  if (
    isApiRequestError(error) &&
    error.code === 'not_found' &&
    (notFoundMessage || forbiddenMessage)
  )
    return notFoundMessage ?? goneMessage;
  if (error instanceof Error) return error.message;
  return 'The request could not be completed.';
}

let authentication: AuthenticationCoordinator | undefined;
let identity: AuthenticationIdentity | undefined;
export function getApiIdentity() {
  return identity ? { ...identity } : undefined;
}
export function setApiIdentity(value?: AuthenticationIdentity) {
  if (identity?.user_id !== value?.user_id) {
    authentication?.cancel();
    window.dispatchEvent(
      new CustomEvent('collector-api-identity-changed', { detail: { userId: value?.user_id } }),
    );
  }
  identity = value ? { ...value } : undefined;
}
export function setRecentAuthenticationHandler(handler?: AuthenticationHandler) {
  authentication?.cancel();
  authentication = handler ? new AuthenticationCoordinator(handler) : undefined;
}
export type ApiRequestInit = RequestInit & {
  authenticationPolicy?: 'retry' | 'review';
  operation?: string;
};
// Asks the person to sign in again through the shared "Confirm it is you"
// prompt, for a step the server refuses without a recent sign-in and that
// api() does not retry by itself (requests under /auth/). Resolves once they
// have; rejects if they cancel or another account signs in.
export async function confirmRecentSignIn(signal?: AbortSignal) {
  const submitted = identity ? { ...identity } : undefined;
  if (!authentication || !submitted) throw new Error('Sign in again, then try once more.');
  await authentication.wait(submitted, signal);
  signal?.throwIfAborted();
  if (identity?.user_id !== submitted.user_id)
    throw new Error('Account changed. Nothing was changed.');
}

export async function api<T = unknown>(path: string, init: ApiRequestInit = {}): Promise<T> {
  // Snapshot mutable request containers before any asynchronous continuation.
  let body = init.body;
  if (body instanceof URLSearchParams) body = new URLSearchParams(body);
  else if (body instanceof ArrayBuffer) body = body.slice(0);
  else if (ArrayBuffer.isView(body))
    body = new Uint8Array(body.buffer, body.byteOffset, body.byteLength).slice();
  else if (body instanceof FormData) {
    const copy = new FormData();
    for (const [key, value] of body.entries()) copy.append(key, value);
    body = copy;
  }
  const request = { ...init, body, headers: new Headers(init.headers) };
  return performRequest<T>(path, request, false, identity ? { ...identity } : undefined);
}

async function performRequest<T>(
  path: string,
  init: ApiRequestInit,
  retried: boolean,
  submittedIdentity?: AuthenticationIdentity,
  busyRetries = 0,
): Promise<T> {
  init.signal?.throwIfAborted();
  if (submittedIdentity && identity?.user_id !== submittedIdentity.user_id)
    throw new Error('Account changed. Open this again before continuing.');
  const method = (init.method || 'GET').toUpperCase();
  const needsCommandKey =
    !['GET', 'HEAD', 'OPTIONS'].includes(method) &&
    !path.startsWith('/auth/') &&
    !/^\/uploads\/[^/]+\/files\//.test(path);
  const headers = new Headers(init.headers);
  if (submittedIdentity && !path.startsWith('/auth/'))
    headers.set('X-Collector-Actor', submittedIdentity.user_id);
  if (init.body && typeof init.body === 'string' && !headers.has('Content-Type'))
    headers.set('Content-Type', 'application/json');
  if (needsCommandKey && !headers.has('Idempotency-Key'))
    headers.set('Idempotency-Key', crypto.randomUUID());
  const { authenticationPolicy = 'retry', operation, ...transport } = init;
  const request: RequestInit = { credentials: 'same-origin', ...transport, headers };
  let response: Response;
  try {
    response = await fetch(`/api/v1${path}`, request);
  } catch (error) {
    if (!needsCommandKey || init.signal?.aborted) throw error;
    response = await fetch(`/api/v1${path}`, request);
  }
  if (!response.ok) {
    let code = `http_${response.status}`;
    let message = `Request failed (${response.status})`;
    try {
      const body = (await response.json()) as { error?: { code?: string; message?: string } };
      code = body.error?.code || code;
      message = body.error?.message || message;
    } catch {}
    if (
      response.status === 503 &&
      code === 'catalog_busy' &&
      ['GET', 'HEAD'].includes(method) &&
      busyRetries < 3
    ) {
      await waitForReadRetry(100 * (busyRetries + 1), init.signal);
      return performRequest<T>(path, init, retried, submittedIdentity, busyRetries + 1);
    }
    if (
      code === 'recent_authentication_required' &&
      !retried &&
      authentication &&
      !path.startsWith('/auth/')
    ) {
      if (!submittedIdentity) throw new Error('Sign in again before resubmitting this action.');
      await authentication.wait(submittedIdentity, init.signal ?? undefined);
      init.signal?.throwIfAborted();
      const verified = await performRequest<AuthenticationIdentity>(
        '/me',
        { signal: init.signal },
        true,
        submittedIdentity,
      );
      if (
        verified.user_id !== submittedIdentity.user_id ||
        identity?.user_id !== submittedIdentity.user_id
      )
        throw new Error('Account changed. The pending action was not submitted.');
      if (authenticationPolicy === 'review')
        throw new ApiRequestError(
          409,
          'authentication_review_required',
          'Your session changed after signing in. Check the session list and try again.',
        );
      if (init.body instanceof ReadableStream)
        throw new Error('Sign-in interrupted this upload. Start it again.');
      return performRequest<T>(
        path,
        { ...request, authenticationPolicy, operation },
        true,
        submittedIdentity,
      );
    }
    throw new ApiRequestError(response.status, code, message, operation);
  }
  const result = response.status === 204 ? (undefined as T) : ((await response.json()) as T);
  init.signal?.throwIfAborted();
  if (submittedIdentity && identity?.user_id !== submittedIdentity.user_id)
    throw new Error('Account changed. Open this again before continuing.');
  return result;
}

export {
  useMusicQueue,
  useMusicPlayback,
  addMusicTracks,
  playNextMusicTracks,
  startMusicTracks,
  pauseMusicPlayback,
  resumeMusicPlayback,
  matchesQueuedTrack,
  audioMediaType,
  queuedMessage,
  queueTooLong,
} from '../player/music-queue';
export type { QueuedTrack, MusicPlaybackState, PlaybackStatus } from '../player/music-queue';

export { OperationScope } from './operation-scope';
// Browser uploads that outlive the page that started them.
export {
  startUpload,
  updateUpload,
  finishUpload,
  failUpload,
  dismissUpload,
  runningUploads,
  uploadsRunning,
  subscribeUploads,
  type UploadState,
} from './uploads';
// The one collection type registry; lazily loaded files read it from here.
export {
  collectionType,
  collectionTypeOf,
  knownCollectionTypes,
  typeIdsWhere,
  typeName,
  registerTypeComponents,
  registerFallbackComponents,
  setTypeDescriptors,
  typeLabel,
  knownSorts,
  knownFilters,
  searchPlaceholder,
} from './collection-types';
export type {
  CollectionTypeParts,
  EntryPartProps,
  CollectionSettingsProps,
  CollectionSettingsSection,
  SettingsRequirement,
  Choice,
  Noun,
  LibrarySort,
  LibraryFilter,
} from './collection-types';
export { useOperationScope } from './use-operation-scope';

export { registerPasskey } from '../settings/passkeys';
export { default as LazyManagement, type ManagementModule } from './lazy-management';

async function waitForReadRetry(milliseconds: number, signal?: AbortSignal | null) {
  signal?.throwIfAborted();
  await new Promise<void>((resolve, reject) => {
    const cancel = () => {
      clearTimeout(timer);
      signal?.removeEventListener('abort', cancel);
      reject(signal?.reason ?? new DOMException('Request cancelled', 'AbortError'));
    };
    const timer = setTimeout(() => {
      signal?.removeEventListener('abort', cancel);
      resolve();
    }, milliseconds);
    signal?.addEventListener('abort', cancel, { once: true });
    if (signal?.aborted) cancel();
  });
}

export {
  usePlaybackPreference,
  setPlaybackPreference,
  validOpusBitrate,
  type PlaybackFormat,
} from '../player/playback-preference';

// Poll responses are bounded JSON projections. Retain the committed value
// when a read returns the same data so dependent effects stay idle.
export function retainUnchanged<T>(current: T, next: T): T {
  return current === next || JSON.stringify(current) === JSON.stringify(next) ? current : next;
}
