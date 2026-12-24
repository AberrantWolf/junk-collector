import DigitalAlbumMatching from './digital-album-matching';
import { SearchInput } from '../shared/search-input';
import { resumableLookup } from './metadata-candidates';
import IdentityCover from './identity-cover';
import { MatchFit, useFileFacts } from './identity-compare';
import {
  isPseudoRelease,
  matchFacts,
  musicReleaseFormatLabel,
  nameSource,
  sourceName,
  identityTools,
  onlineSearchProvider,
  onlineCoverProvider,
} from './identity-model';
import MusicBrainzDiscSubmission from './musicbrainz-disc-submission';
import { presentationLabel } from '../shared/presentation-labels';

// The Identity tab's body: what an entry is called and how we know. The
// chosen match beside your files, other matches, search, the name, and the
// cover. Owned by chunk E2.

import React, {
  useEffect,
  useRef,
  useState,
  api,
  useOperationScope,
  isApiRequestError,
  requestErrorMessage,
  retainUnchanged,
} from '@collector/runtime';
import type { components } from '../generated/api';

type Item = components['schemas']['PresentedItem'];
type Review = components['schemas']['MetadataReviewView'];
type Candidate = components['schemas']['MetadataCandidateView'];
type AuthorityChange = components['schemas']['MetadataAuthorityChange'];
type Acquire = components['schemas']['AcquireMetadataCommand'];
type ArtworkOption = components['schemas']['MetadataArtworkOption'];
type Job = components['schemas']['JobView'];
type LookupKind = components['schemas']['MetadataLookupKind'];
type Resolution = components['schemas']['MetadataResolutionView'];
// What the entry still needs is the problem strip's, above the tabs; this
// body lists only the reasons accepted as is, each with its Undo.
type Props = {
  userId: string;
  item: Item;
  onChanged: (item: Item) => void;
  onSessionExpired: () => void;
};
type Feedback = { kind: 'success' | 'error'; text: string };
type Stage = Resolution['stage'];
type Pending = {
  jobId: string;
  stage: Stage;
  commandKey: string;
  expectedRevision?: number;
  expectedGeneration?: number;
};
const activeStates = new Set<Job['state']>(['queued', 'running', 'cancel_requested']);
import { DigitalSource, ProviderArtwork, identityKey, sourceLabel } from './metadata-review-parts';

export default function MetadataReview({ userId, item, onChanged, onSessionExpired }: Props) {
  const [review, setReview] = useState<Review>();
  const [loading, setLoading] = useState(true);
  const [feedback, setFeedback] = useState<Feedback>();
  const [busy, setBusy] = useState(false);
  const [lookupId, setLookupId] = useState('');
  const [lookupKind, setLookupKind] = useState<LookupKind>('search');
  const [lookupValue, setLookupValue] = useState('');
  const [discogsDraft, setDiscogsDraft] = useState(item.music_details?.discogs_release_id ?? '');
  const [editions, setEditions] = useState<components['schemas']['MusicBrainzEditionsPage']>();
  const [editionsLoading, setEditionsLoading] = useState(false);
  const [editionsError, setEditionsError] = useState('');
  const [forceRefresh, setForceRefresh] = useState(true);
  const [systemDraft, setSystemDraft] = useState('');
  const systemTouched = useRef(false);
  const [gameWork, setGameWork] = useState<Job[]>([]);
  const [gameJobs, setGameJobs] = useState<string[]>(() => {
    try {
      return JSON.parse(
        sessionStorage.getItem(`collector.game-identification.${userId}.${item.id}`) || '[]',
      );
    } catch {
      return [];
    }
  });
  // What this entry's type offers, from the server's review (none until it loads).
  const tools = identityTools(review);
  const terms = review?.terms ?? {
    singular: 'entry',
    plural: 'entries',
    choice: 'match',
    subtitle: 'subtitle',
  };
  useEffect(() => {
    setDiscogsDraft(item.music_details?.discogs_release_id ?? '');
  }, [item.id, item.music_details?.discogs_release_id]);
  useEffect(() => {
    setEditions(undefined);
    setEditionsError('');
  }, [item.id, item.music_details?.musicbrainz_release_id]);
  async function loadEditions() {
    setEditionsLoading(true);
    setEditionsError('');
    try {
      const page = await api<components['schemas']['MusicBrainzEditionsPage']>(
        `/items/${item.id}/metadata/musicbrainz-editions`,
        { operation: 'Browse MusicBrainz editions' },
      );
      setEditions(page);
    } catch (e) {
      if (isApiRequestError(e) && e.code === 'unauthenticated')
        callbacks.current.onSessionExpired();
      else setEditionsError(requestErrorMessage(e));
    } finally {
      setEditionsLoading(false);
    }
  }
  const [titleDraft, setTitleDraft] = useState('');
  const [subtitleDraft, setSubtitleDraft] = useState('');
  const draftsTouched = useRef(false);
  const [artworkRelease, setArtworkRelease] = useState('');
  const [artworkListing, setArtworkListing] = useState<{
    jobId: string;
    options: ArtworkOption[];
  }>();
  const artworkOptions = artworkListing?.options ?? [];
  const artworkGeneration = useRef(0);
  const [pending, setPending] = useState<Pending>();
  const pendingRef = useRef<Pending | undefined>(undefined);
  pendingRef.current = pending;
  const [job, setJob] = useState<Job>();
  const [completionRetry, setCompletionRetry] = useState(0);
  const [candidateLimit, setCandidateLimit] = useState(25);
  const [candidateSearch, setCandidateSearch] = useState('');
  const [showOtherCandidates, setShowOtherCandidates] = useState(false);
  const lifecycle = useRef(new AbortController());
  const loads = useOperationScope(item.id);
  const latestItem = useRef(item);
  latestItem.current = item;
  const latestReview = useRef(review);
  latestReview.current = review;
  const callbacks = useRef({ onChanged, onSessionExpired });
  callbacks.current = { onChanged, onSessionExpired };
  const draftKey = `collector.metadata.${userId}.${item.id}.draft`;
  useEffect(() => {
    if (!review) return;
    const title =
      review.authority.field_overrides.find((value) => value.field === 'title')?.value ??
      review.display.title.value;
    const subtitle =
      review.authority.field_overrides.find((value) => value.field === 'subtitle')?.value ??
      review.display.subtitle?.value ??
      '';
    if (titleDraft === title && subtitleDraft === subtitle) draftsTouched.current = false;
  }, [titleDraft, subtitleDraft, review]);
  const storageKey = `collector.metadata.${item.id}.pending`;
  async function dismissLookup() {
    const current = pending;
    if (!current) return;
    if (job?.retryable) {
      setBusy(true);
      try {
        await request(`/jobs/${current.jobId}/dismiss`, { method: 'POST' });
        window.dispatchEvent(new Event('collector-jobs-updated'));
      } catch (error) {
        report(error);
        return;
      } finally {
        if (!lifecycle.current.signal.aborted) setBusy(false);
      }
    }
    rememberPending(undefined);
    setJob(undefined);
    setFeedback(undefined);
    void load(true);
    void refreshItem().catch(() => {});
  }
  function rememberPending(value?: Pending) {
    pendingRef.current = value;
    if (value) localStorage.setItem(storageKey, JSON.stringify(value));
    else localStorage.removeItem(storageKey);
    setPending(value);
  }
  async function request<T = unknown>(path: string, init: RequestInit = {}): Promise<T> {
    const signal = init.signal
      ? AbortSignal.any([init.signal, lifecycle.current.signal])
      : lifecycle.current.signal;
    signal.throwIfAborted();
    const result = await api<T>(path, { ...init, signal });
    signal.throwIfAborted();
    return result;
  }
  function report(error: unknown, message?: string) {
    if (
      lifecycle.current.signal.aborted ||
      (error instanceof DOMException && error.name === 'AbortError')
    )
      return;
    if (isApiRequestError(error) && error.code === 'unauthenticated') {
      callbacks.current.onSessionExpired();
      return;
    }
    setFeedback({ kind: 'error', text: requestErrorMessage(error, message) });
  }
  async function refreshItem(signal?: AbortSignal) {
    const next = await request<Item>(`/items/${item.id}`, { signal });
    if (retainUnchanged(latestItem.current, next) !== latestItem.current)
      callbacks.current.onChanged(next);
  }
  async function load(preserveDraft = true, signal?: AbortSignal) {
    if (!signal) setLoading(true);
    let loaded: Review | undefined;
    await loads.run(
      (attempt) =>
        request<Review>(`/items/${item.id}/metadata`, {
          signal: signal ? AbortSignal.any([attempt.signal, signal]) : attempt.signal,
        }),
      {
        success: (next) => {
          loaded = next;
          if (retainUnchanged(latestReview.current, next) === latestReview.current) return;
          setReview(next);
          latestReview.current = next;
          const system = next.display.domain_fields?.platform;
          if (!systemTouched.current) {
            setSystemDraft(system?.source.source === 'manual' ? system.value : '');
          }
          if (!preserveDraft || !draftsTouched.current) {
            setTitleDraft(
              next.authority.field_overrides.find((value) => value.field === 'title')?.value ??
                next.display.title.value,
            );
            setSubtitleDraft(
              next.authority.field_overrides.find((value) => value.field === 'subtitle')?.value ??
                next.display.subtitle?.value ??
                '',
            );
            draftsTouched.current = false;
          }
        },
        failure: (error) => report(error, 'Your role in this collection can’t change metadata.'),
        settled: () => setLoading(false),
      },
    );
    return loaded;
  }

  useEffect(() => {
    lifecycle.current = new AbortController();
    function syncResolutions() {
      const generation = artworkGeneration.current;
      void request<Resolution[]>(`/items/${item.id}/metadata/resolutions`)
        .then((values) => {
          if (generation !== artworkGeneration.current) return;
          const active = resumableLookup(values);
          if (active) {
            rememberPending({
              jobId: active.job.id,
              stage: active.stage,
              commandKey: `${active.job.id}:${active.job.attempt}`,
            });
          } else {
            const hadPending = !!pendingRef.current;
            rememberPending(undefined);
            if (hadPending) {
              setJob(undefined);
              setFeedback(undefined);
            }
          }
          // The newest listing owns these choices, even while pending or when empty.
          const listing = values.find(
            (value) => value.stage === 'artwork_listing' || value.result?.artwork_options.length,
          );
          setArtworkListing(
            listing
              ? { jobId: listing.job.id, options: listing.result?.artwork_options ?? [] }
              : undefined,
          );
        })
        .catch(report);
    }
    syncResolutions();
    window.addEventListener('collector-jobs-updated', syncResolutions);
    // Typing in the name is not kept across visits: leaving the page says
    // it will be lost. Drop drafts an older version kept.
    try {
      sessionStorage.removeItem(draftKey);
    } catch {
      /* Storage may be blocked. */
    }
    void load(true);
    return () => {
      window.removeEventListener('collector-jobs-updated', syncResolutions);
      lifecycle.current.abort();
      loads.cancel();
    };
  }, [item.id]);
  // Other imports/analysis and periodic edition maintenance can change the fit
  // while this panel stays open. Preserve drafts and fence polls during mutations.
  useEffect(() => {
    if (!tools.onlineSearch || busy || (pending && (!job || activeStates.has(job.state)))) return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      try {
        const before = latestReview.current;
        const header = await request<{ revision: string }>(`/items/${item.id}/metadata/summary`, {
          signal: controller.signal,
        });
        if (controller.signal.aborted || header.revision === before?.read_revision) return;
        const next = await load(true, controller.signal);
        if (controller.signal.aborted) return;
        if (
          next &&
          before &&
          (next.revision !== before.revision ||
            JSON.stringify(next.display) !== JSON.stringify(before.display))
        )
          await refreshItem(controller.signal);
      } catch (error) {
        if (!controller.signal.aborted) report(error);
      } finally {
        if (!controller.signal.aborted) timer = setTimeout(() => void poll(), 3000);
      }
    }
    timer = setTimeout(() => void poll(), 3000);
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [item.id, tools.onlineSearch, busy, pending?.jobId, job?.state]);
  useEffect(() => {
    if (!lookupId.startsWith('custom-')) return;
    setLookupKind(
      lookupId === 'custom-release'
        ? 'release_id'
        : lookupId === 'custom-disc'
          ? 'disc_id'
          : 'search',
    );
    setLookupValue('');
  }, [lookupId]);
  useEffect(() => {
    if (
      !review ||
      lookupId.startsWith('custom-') ||
      review.lookup_choices.some((value) => value.id === lookupId)
    )
      return;
    const choice =
      review.lookup_choices.find((value) => value.recommended) || review.lookup_choices[0];
    if (choice) {
      setLookupId(choice.id);
      setLookupKind(choice.kind);
      setLookupValue(choice.value);
    }
  }, [review, lookupId]);
  useEffect(() => {
    if (!pending || !review) return;
    const controller = new AbortController();
    const generation = artworkGeneration.current;
    let timer: ReturnType<typeof setTimeout> | undefined;
    async function poll() {
      try {
        const value = await request<Job>(`/jobs/${pending!.jobId}`, { signal: controller.signal });
        setJob(value);
        if (activeStates.has(value.state)) {
          timer = setTimeout(poll, 1000);
          return;
        }
        if (value.state !== 'completed') {
          setFeedback({
            kind: 'error',
            text: value.error || `Lookup ${presentationLabel(value.state)}.`,
          });
          window.dispatchEvent(new Event('collector-jobs-updated'));
          return;
        }
        const results = await request<Resolution[]>(`/items/${item.id}/metadata/resolutions`, {
          signal: controller.signal,
        });
        const resolution = results.find((result) => result.job.id === value.id);
        const result = resolution?.result;
        if (!result)
          throw new Error('Lookup finished but the results didn’t load. Choose Reload results.');
        if (generation !== artworkGeneration.current) return;
        const listing = results.find(
          (entry) => entry.stage === 'artwork_listing' || entry.result?.artwork_options.length,
        );
        setArtworkListing(
          listing
            ? { jobId: listing.job.id, options: listing.result?.artwork_options ?? [] }
            : undefined,
        );
        const refreshed = await load(true);
        if (!refreshed)
          throw new Error('Lookup finished but the page didn’t refresh. Choose Reload results.');
        setFeedback({
          kind: result?.artwork_error ? 'error' : 'success',
          text: result?.artwork_error
            ? `Metadata refreshed. The cover could not be fetched: ${result.artwork_error}`
            : result?.outcome === 'no_match'
              ? `No ${terms.singular} match was found.`
              : result?.outcome === 'candidates'
                ? 'Metadata refreshed.'
                : result?.artwork_options.length
                  ? 'Choose an image to save below.'
                  : pending!.stage === 'artwork_listing'
                    ? 'No cover was found for this release.'
                    : 'Cover lookup finished.',
        });
        await refreshItem(controller.signal).catch((error) => {
          throw new Error(
            `Lookup completed. Entry refresh failed: ${requestErrorMessage(error)} Choose Reload results.`,
          );
        });
        if (!result?.artwork_error) rememberPending(undefined);
        window.dispatchEvent(new Event('collector-jobs-updated'));
      } catch (error) {
        if (!controller.signal.aborted) {
          report(error);
          timer = setTimeout(poll, 2500);
        }
      }
    }
    void poll();
    return () => {
      controller.abort();
      if (timer) clearTimeout(timer);
    };
  }, [pending?.jobId, pending?.commandKey, !!review, completionRetry]);
  async function acquire(command: Acquire, next: { stage: Stage }) {
    setBusy(true);
    setFeedback(undefined);
    artworkGeneration.current += 1;
    if (next.stage === 'artwork_listing') setArtworkListing(undefined);
    try {
      const accepted = await request<{ job_id: string }>(`/items/${item.id}/metadata/resolutions`, {
        method: 'POST',
        body: JSON.stringify({ lookup: command, acquire_artwork: next.stage === 'metadata' }),
      });
      rememberPending({
        jobId: accepted.job_id,
        commandKey: crypto.randomUUID(),
        expectedRevision: review?.revision,
        expectedGeneration: item.workflow_generation,
        ...next,
      });
      setJob(undefined);
    } catch (error) {
      report(error);
    } finally {
      if (!lifecycle.current.signal.aborted) setBusy(false);
    }
  }
  async function startLookup() {
    let command: Acquire;
    if (lookupKind === 'release_id')
      command = { source: 'music_brainz_release', release_id: lookupValue, refresh: forceRefresh };
    else if (lookupKind === 'disc_id')
      command = { source: 'music_brainz_disc', disc_id: lookupValue, refresh: forceRefresh };
    else command = { source: 'music_brainz_search', query: lookupValue, refresh: forceRefresh };
    await acquire(command, { stage: 'metadata' });
  }
  // Saves one change to the name, match or cover choices. It reads the
  // newest review, so changes made one after another each build on the last.
  async function update(change: AuthorityChange, success = 'Saved.') {
    const current = latestReview.current;
    if (!current) return;
    let committed = false;
    setBusy(true);
    setFeedback(undefined);
    try {
      const next = await request<Review>(`/items/${item.id}/metadata`, {
        method: 'PUT',
        body: JSON.stringify({ expected_revision: current.revision, change }),
      });
      committed = true;
      setReview(next);
      latestReview.current = next;
      const system = next.display.domain_fields?.platform;
      systemTouched.current = false;
      setSystemDraft(system?.source.source === 'manual' ? system.value : '');
      if (!draftsTouched.current) {
        setTitleDraft(
          next.authority.field_overrides.find((value) => value.field === 'title')?.value ??
            next.display.title.value,
        );
        setSubtitleDraft(
          next.authority.field_overrides.find((value) => value.field === 'subtitle')?.value ??
            next.display.subtitle?.value ??
            '',
        );
      }
      await refreshItem();
      setFeedback({ kind: 'success', text: success });
      return next;
    } catch (error) {
      if (committed) {
        setFeedback({
          kind: 'error',
          text: `Saved. Reloading the entry failed: ${requestErrorMessage(error)} Choose Reload to try again.`,
        });
      } else if (isApiRequestError(error) && error.code === 'revision_conflict') {
        try {
          await load(true);
          if (!lifecycle.current.signal.aborted)
            setFeedback({
              kind: 'error',
              text: 'This entry changed while you were editing. Your typing is still here; check it and save again.',
            });
        } catch (refreshError) {
          report(
            new Error(
              `${requestErrorMessage(error)} Reloading also failed: ${requestErrorMessage(refreshError)}`,
            ),
          );
        }
      } else report(error);
    } finally {
      if (!lifecycle.current.signal.aborted) setBusy(false);
    }
  }
  // Typing in the name makes it yours: each changed field is saved as your
  // own. An emptied second line is saved as empty, which hides it.
  async function saveName() {
    const current = latestReview.current;
    if (!current) return;
    const shown = (field: 'title' | 'subtitle') =>
      current.authority.field_overrides.find((value) => value.field === field)?.value ??
      (field === 'title' ? current.display.title.value : (current.display.subtitle?.value ?? ''));
    const changes: AuthorityChange[] = [];
    if (titleDraft.trim() !== shown('title'))
      changes.push({
        change: 'set_field_override',
        field: 'title',
        value: titleDraft.trim(),
        language: null,
      });
    if (subtitleDraft.trim() !== shown('subtitle'))
      changes.push({
        change: 'set_field_override',
        field: 'subtitle',
        value: subtitleDraft.trim(),
        language: null,
      });
    for (const change of changes) {
      if (!(await update(change, 'Name saved.'))) return;
    }
    settleName();
  }
  // After a save, the fields show what is now stored, and nothing is unsaved.
  function settleName() {
    const next = latestReview.current;
    if (!next) return;
    draftsTouched.current = false;
    setTitleDraft(
      next.authority.field_overrides.find((value) => value.field === 'title')?.value ??
        next.display.title.value,
    );
    setSubtitleDraft(
      next.authority.field_overrides.find((value) => value.field === 'subtitle')?.value ??
        next.display.subtitle?.value ??
        '',
    );
  }
  // Puts back the name the match (or the import) gives, dropping yours.
  async function useMatchName() {
    const current = latestReview.current;
    if (!current) return;
    for (const field of ['title', 'subtitle'] as const) {
      if (
        current.authority.field_overrides.some((value) => value.field === field) &&
        !(await update({ change: 'clear_field_override', field }, 'Using the match’s name.'))
      )
        return;
    }
    settleName();
  }
  async function identifyGame() {
    setBusy(true);
    setFeedback(undefined);
    try {
      const ids = await request<string[]>(`/items/${item.id}/identify-game`, { method: 'POST' });
      sessionStorage.setItem(
        `collector.game-identification.${userId}.${item.id}`,
        JSON.stringify(ids),
      );
      setGameJobs(ids);
      setFeedback({ kind: 'success', text: 'Game identification queued.' });
    } catch (error) {
      report(error);
    } finally {
      if (!lifecycle.current.signal.aborted) setBusy(false);
    }
  }
  useEffect(() => {
    if (!gameJobs.length) return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    async function poll() {
      try {
        const jobs = await Promise.all(
          gameJobs.map((id) => request<Job>(`/jobs/${id}`, { signal: controller.signal })),
        );
        if (controller.signal.aborted) return;
        setGameWork((current) => retainUnchanged(current, jobs));
        if (jobs.some((job) => activeStates.has(job.state))) {
          timer = setTimeout(poll, 1000);
          return;
        }
        await load(true, controller.signal);
        await refreshItem(controller.signal);
        const failed = jobs.filter((job) => job.state !== 'completed');
        setFeedback({
          kind: failed.length ? 'error' : 'success',
          text: failed.length
            ? `${failed.length} identifications failed or were cancelled. Check each result below.`
            : 'Game identification finished.',
        });
        sessionStorage.removeItem(`collector.game-identification.${userId}.${item.id}`);
        setGameJobs([]);
      } catch (error) {
        if (!controller.signal.aborted) {
          report(error);
          timer = setTimeout(poll, 2500);
        }
      }
    }
    void poll();
    return () => {
      controller.abort();
      if (timer) clearTimeout(timer);
    };
  }, [gameJobs, item.id]);
  useEffect(() => {
    if (!tools.catalogIdentification) return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    let previous = '';
    async function poll() {
      try {
        const page = await request<components['schemas']['Page_WorkEntry']>(
          `/work?item_id=${item.id}&limit=100`,
          { signal: controller.signal },
        );
        const signature = JSON.stringify(
          page.items
            .filter((entry) => entry.kind === 'game_identification' || entry.kind === 'import')
            .map((entry) => [entry.target.id, entry.status, entry.updated_at]),
        );
        if (controller.signal.aborted) return;
        if (signature !== previous) {
          await load(true, controller.signal);
          await refreshItem(controller.signal);
          previous = signature;
        }
        if (!controller.signal.aborted) timer = setTimeout(poll, 2000);
      } catch (error) {
        if (!controller.signal.aborted) {
          report(error);
          timer = setTimeout(poll, 4000);
        }
      }
    }
    void poll();
    return () => {
      controller.abort();
      if (timer) clearTimeout(timer);
    };
  }, [item.id, tools.catalogIdentification]);
  async function applyCatalog(source: Review['catalog_sources'][number]) {
    if (!review) return;
    setBusy(true);
    setFeedback(undefined);
    try {
      const next = await request<Review>(`/items/${item.id}/metadata/refresh`, {
        method: 'POST',
        body: JSON.stringify({
          expected_revision: review.revision,
          snapshot_id: source.snapshot_id,
          source_observation_id: source.observation_id,
          artwork: [],
        }),
      });
      setReview(next);
      await refreshItem().catch((error) => {
        throw new Error(
          `Catalog details applied. Entry refresh failed: ${requestErrorMessage(error)} Refresh the panel to reload.`,
        );
      });
      setFeedback({ kind: 'success', text: 'Catalog details applied.' });
    } catch (error) {
      report(error);
    } finally {
      if (!lifecycle.current.signal.aborted) setBusy(false);
    }
  }
  async function cancelJob() {
    if (!pending) return;
    try {
      await request(`/jobs/${pending.jobId}`, { method: 'DELETE' });
      setFeedback({ kind: 'success', text: 'Cancellation requested.' });
    } catch (error) {
      report(error);
    }
  }
  async function retryJob() {
    if (!pending) return;
    setBusy(true);
    try {
      const accepted = await request<Job>(`/jobs/${pending.jobId}/retry`, {
        method: 'POST',
      });
      rememberPending({
        ...pending,
        jobId: accepted.id,
        commandKey: `${accepted.id}:${accepted.attempt}`,
        expectedRevision: undefined,
      });
      window.dispatchEvent(new Event('collector-jobs-updated'));
      setFeedback({ kind: 'success', text: 'Retry queued.' });
    } catch (error) {
      report(error);
    } finally {
      if (!lifecycle.current.signal.aborted) setBusy(false);
    }
  }
  async function retryCompletion() {
    await load(true);
    setCompletionRetry((value) => value + 1);
  }
  const fileFacts = useFileFacts(
    item,
    !!review?.candidates.some((candidate) => candidate.music_layout),
    () => callbacks.current.onSessionExpired(),
  );
  if (loading && !review)
    return (
      <section className="metadata-review" aria-label="Name, match and cover">
        <p role="status">Loading…</p>
      </section>
    );
  if (!review)
    return (
      <section className="metadata-review" aria-label="Name, match and cover">
        {feedback && (
          <p role="alert" className="error">
            {feedback.text}
          </p>
        )}
        <button onClick={() => void load(false)}>Try again</button>
      </section>
    );
  const can = review.permissions.can_update;
  // A match's source by the name the server gives it.
  const providerName = (id: string) => sourceName(review, id);
  const selectedKey =
    review.authority.selected_candidate && identityKey(review.authority.selected_candidate);
  const mb = review.providers.find((value) => value.id === onlineSearchProvider);
  const caa = review.providers.find((value) => value.id === onlineCoverProvider);
  const discogsProvider = review.providers.find(
    (value) => value.id === 'org.junk.providers.discogs',
  );
  const titleOverride = review.authority.field_overrides.find((value) => value.field === 'title');
  const subtitleOverride = review.authority.field_overrides.find(
    (value) => value.field === 'subtitle',
  );
  const tentative = review.display.resolution === 'tentative';
  const activeCandidate =
    !tentative && review.display.candidate
      ? review.candidates.find(
          (candidate) => identityKey(candidate.identity) === identityKey(review.display.candidate!),
        )
      : undefined;
  const proposed = review.candidates.find(
    (candidate) =>
      identityKey(candidate.identity) ===
      identityKey(
        review.authority.selected_candidate ||
          review.proposed_candidate || {
            provider: '',
            provider_record_id: '',
            provider_record_version: null,
          },
      ),
  );
  // The match shown first: the one in use or, while nothing is settled, the
  // one suggested.
  const chosen = activeCandidate ?? (tentative ? proposed : undefined);
  const chosenKey = chosen && identityKey(chosen.identity);
  const candidateQuery = candidateSearch.trim().toLocaleLowerCase();
  const albumCandidates =
    tools.onlineSearch && !showOtherCandidates
      ? review.candidates.filter(
          (candidate) =>
            candidate.selected ||
            candidate.accepted_automatically ||
            candidate.unmatched ||
            (candidate.current &&
              (candidate.strength === 'disc_layout' || candidate.strength === 'identifier')),
        )
      : review.candidates;
  const hiddenCandidates = review.candidates.length - albumCandidates.length;
  const others = albumCandidates.filter(
    (candidate) => identityKey(candidate.identity) !== chosenKey,
  );
  const matchingOthers = (
    candidateQuery
      ? others.filter((candidate) =>
          [
            candidate.title.value,
            candidate.subtitle?.value,
            candidate.identity.provider_record_id,
          ].some((value) => value?.toLocaleLowerCase().includes(candidateQuery)),
        )
      : others
  ).sort((left, right) => Number(right.current) - Number(left.current));
  const visibleOthers = matchingOthers.slice(0, candidateLimit);
  const shownTitle = titleOverride?.value ?? review.display.title.value;
  const shownSubtitle = subtitleOverride?.value ?? review.display.subtitle?.value ?? '';
  const nameUnsaved =
    draftsTouched.current && (titleDraft !== shownTitle || subtitleDraft !== shownSubtitle);
  const subtitleLabel = terms.subtitle[0].toUpperCase() + terms.subtitle.slice(1);
  const fromFiles = item.captures.length > 0;
  const savedSystem =
    review.display.domain_fields?.platform?.source.source === 'manual'
      ? review.display.domain_fields.platform.value
      : '';
  // The system as the match or the files' own header or extension name it
  // (the same one the entry header shows).
  const detectedSystem = proposed?.details?.system
    ? String(proposed.details.system)
    : !savedSystem
      ? review.display.domain_fields?.platform?.value || item.detected_system || undefined
      : item.detected_system || undefined;
  const lookupRunning = !!pending && (!job || activeStates.has(job.state));
  function card(candidate: Candidate, first: boolean) {
    const key = identityKey(candidate.identity);
    const musicBrainz = candidate.identity.provider === onlineSearchProvider;
    const inUse = !!activeCandidate && key === identityKey(activeCandidate.identity);
    const facts = matchFacts(candidate);
    const releaseFormat = musicReleaseFormatLabel(candidate.music_layout);
    const pseudoRelease = isPseudoRelease(candidate);
    return (
      <article
        className={`candidate ${candidate.current ? 'current' : 'historical'}${first ? ' in-use' : ''}`}
        key={key}
        aria-label={first ? 'Chosen match' : undefined}
      >
        <div>
          {first && (
            <span className="candidate-use-badge">
              {!inUse
                ? 'Suggested, not chosen yet'
                : selectedKey === key
                  ? 'Chosen by you'
                  : 'Picked automatically'}
            </span>
          )}
          <strong lang={candidate.title.language || undefined}>{candidate.title.value}</strong>
          <span lang={candidate.subtitle?.language || undefined}>
            {candidate.subtitle?.value || `No ${terms.subtitle}`}
            {candidate.music_layout?.edition ? ` · ${candidate.music_layout.edition}` : ''}
          </span>
          <small>
            {candidate.provider_label} · {sourceLabel(candidate)}
            {releaseFormat ? ` · ${releaseFormat}` : ''}
            {pseudoRelease ? ' · Pseudo-Release' : ''}
            {!candidate.current ? ' · Earlier result' : ''}
            {candidate.title.language ? ` · ${candidate.title.language}` : ''}
          </small>
          {pseudoRelease && inUse && (
            <small className="muted">
              Pseudo-Release: a MusicBrainz translation or transliteration of an official release.
              It normally doesn’t list Disc IDs — assign discs in Edit tracks on the Overview tab
              instead, or submit Disc IDs to the official release it translates.
            </small>
          )}
          {musicBrainz &&
            inUse &&
            !(candidate.details as { details_fetched?: boolean } | null)?.details_fetched && (
              <small className="muted">
                Saved before credits and labels were fetched — refresh to check.
              </small>
            )}
          {facts.length > 0 && (
            <details className="candidate-facts">
              <summary>About this match</summary>
              <dl>
                {facts.map((fact) => (
                  <React.Fragment key={fact.label}>
                    <dt>{fact.label}</dt>
                    <dd>
                      {fact.href ? (
                        <a href={fact.href} target="_blank" rel="noopener noreferrer">
                          {fact.value}
                        </a>
                      ) : (
                        fact.value
                      )}
                    </dd>
                  </React.Fragment>
                ))}
              </dl>
            </details>
          )}
          {candidate.music_layout && (
            <MatchFit
              layout={candidate.music_layout}
              facts={fileFacts.facts}
              failed={fileFacts.failed}
              open={first}
            />
          )}
        </div>
        <div className="candidate-actions">
          {musicBrainz && inUse && !pseudoRelease && (
            <MusicBrainzDiscSubmission
              key={`${item.id}/${key}`}
              itemId={item.id}
              releaseId={candidate.identity.provider_record_id}
              refreshKey={JSON.stringify([
                review!.revision,
                item.revision,
                item.captures.map((capture) => [capture.id, capture.revision]),
              ])}
              suspended={busy || lookupRunning}
              onSessionExpired={() => callbacks.current.onSessionExpired()}
            />
          )}
          {selectedKey === key ? (
            <button
              disabled={busy || !can}
              onClick={() =>
                void update({ change: 'clear_selected_candidate' }, 'Matching is automatic again.')
              }
            >
              Use automatic {terms.singular} matching
            </button>
          ) : (
            !inUse && (
              <button
                className={first ? 'primary' : undefined}
                disabled={busy || !can}
                onClick={() =>
                  void update(
                    { change: 'select_candidate', candidate: candidate.identity },
                    'Match chosen.',
                  )
                }
              >
                Use this {terms.choice}
              </button>
            )
          )}
          {inUse && (
            <>
              <button
                type="button"
                disabled={busy || !can}
                onClick={() =>
                  void update({ change: 'detach_match', include_discogs: false }, 'Match detached.')
                }
              >
                Detach match
              </button>
              {item.music_details?.discogs_release_id && (
                <button
                  type="button"
                  disabled={busy || !can}
                  onClick={() =>
                    void update(
                      { change: 'detach_match', include_discogs: true },
                      'MusicBrainz and Discogs matches detached.',
                    )
                  }
                >
                  Detach both
                </button>
              )}
            </>
          )}
          {musicBrainz && (
            <a
              className="button-link"
              href={`https://musicbrainz.org/release/${candidate.identity.provider_record_id}`}
              target="_blank"
              rel="noopener noreferrer"
            >
              Open on MusicBrainz ↗
            </a>
          )}
          {musicBrainz && (
            <button
              disabled={busy || !!pending || !mb?.can_acquire}
              onClick={() =>
                void acquire(
                  {
                    source: 'music_brainz_release',
                    release_id: candidate.identity.provider_record_id,
                    refresh: true,
                  },
                  { stage: 'metadata' },
                )
              }
            >
              Refresh release and tracks
            </button>
          )}
          {musicBrainz && (
            <button
              disabled={busy || !!pending || !caa?.can_acquire}
              onClick={() =>
                void acquire(
                  { source: 'cover_art_listing', candidate: candidate.identity },
                  { stage: 'artwork_listing' },
                )
              }
            >
              Find cover art
            </button>
          )}
        </div>
      </article>
    );
  }
  return (
    <section
      className="metadata-review identity-body"
      data-unsaved={nameUnsaved}
      aria-label="Name, match and cover"
    >
      <div className="identity-toolbar">
        <button
          disabled={busy}
          onClick={() => void Promise.all([load(true), refreshItem()]).catch(report)}
        >
          Reload
        </button>
      </div>
      {feedback && (
        <p
          role={feedback.kind === 'error' ? 'alert' : 'status'}
          className={`notice ${feedback.kind === 'error' ? 'error' : ''}`}
        >
          {feedback.text}
        </p>
      )}
      {!!review.accepted_reasons.length && (
        <section className="notice metadata-attention" aria-label="Accepted as is">
          <p className="muted">
            Accepted as is:{' '}
            {review.accepted_reasons.map((reason) => (
              <span key={reason.code} className="accepted-reason">
                {reason.label}
                {can && (
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() =>
                      void update({ change: 'clear_accepted_review', reason: reason.code })
                    }
                  >
                    Undo
                  </button>
                )}
              </span>
            ))}
          </p>
        </section>
      )}
      {pending && (
        <article className="metadata-job" aria-live="polite">
          <strong>
            {pending.stage.startsWith('artwork') ? 'Looking for covers' : 'Looking up the match'}
          </strong>
          <span>
            {job
              ? `${presentationLabel(job.state)} · ${presentationLabel(job.phase)}`
              : 'Loading lookup…'}
          </span>
          {job?.error && <p className="error">{job.error}</p>}
          <div className="button-row">
            {job?.cancellable && (
              <button disabled={busy} onClick={() => void cancelJob()}>
                Cancel lookup
              </button>
            )}
            {job?.retryable && (
              <button disabled={busy} onClick={() => void retryJob()}>
                Retry lookup
              </button>
            )}
            {job?.state === 'completed' && (
              <button disabled={busy} onClick={() => void retryCompletion()}>
                Reload results
              </button>
            )}
            {job && !activeStates.has(job.state) && (
              <button disabled={busy} onClick={() => void dismissLookup()}>
                Dismiss lookup
              </button>
            )}
          </div>
        </article>
      )}

      <section
        className="identity-section"
        id="fix-name"
        aria-labelledby="identity-name-heading"
        data-unsaved={nameUnsaved}
      >
        <h4 id="identity-name-heading">Name</h4>
        <form
          className="identity-name"
          onSubmit={(event) => {
            event.preventDefault();
            void saveName();
          }}
        >
          <div className="form-grid">
            <div>
              <label>
                Title
                <input
                  lang={titleOverride ? undefined : review.display.title.language || undefined}
                  disabled={busy || !can}
                  value={titleDraft}
                  onChange={(event) => {
                    draftsTouched.current = true;
                    setTitleDraft(event.target.value);
                  }}
                />
              </label>
              <small>{nameSource(review.display.title, fromFiles, providerName)}</small>
            </div>
            <div>
              <label>
                {subtitleLabel}
                <input
                  disabled={busy || !can}
                  value={subtitleDraft}
                  onChange={(event) => {
                    draftsTouched.current = true;
                    setSubtitleDraft(event.target.value);
                  }}
                />
              </label>
              <small>{nameSource(review.display.subtitle, fromFiles, providerName)}</small>
            </div>
          </div>
          <div className="button-row">
            <button
              className="primary"
              disabled={busy || !can || !nameUnsaved || !titleDraft.trim()}
            >
              Save name
            </button>
            {(titleOverride || subtitleOverride) && (
              <button type="button" disabled={busy || !can} onClick={() => void useMatchName()}>
                {activeCandidate ? 'Use the match’s name' : 'Use the name it was added with'}
              </button>
            )}
          </div>
        </form>
        {activeCandidate && (titleOverride || subtitleOverride) && (
          <p className="muted">
            The match calls it “{activeCandidate.title.value}”
            {activeCandidate.subtitle?.value ? `, ${activeCandidate.subtitle.value}` : ''}.
          </p>
        )}
      </section>
      {(review.digital_source_eligible || review.display.domain_fields?.digital_source) && (
        <DigitalSource
          review={review}
          busy={busy}
          onSave={(source) => {
            const previous = review.authority.domain_overrides;
            const payload =
              previous?.payload &&
              typeof previous.payload === 'object' &&
              !Array.isArray(previous.payload)
                ? previous.payload
                : {};
            return update(
              {
                change: 'set_domain_overrides',
                overrides: {
                  module: item.domain.module,
                  schema_version:
                    review.domain_schema_version ??
                    previous?.schema_version ??
                    item.domain.schema_version,
                  payload: { ...payload, digital_source: source },
                },
              },
              'Source saved.',
            );
          }}
        />
      )}
      {tools.systemChoice && (
        <section
          className="metadata-overrides"
          aria-label="System"
          data-unsaved={systemTouched.current && systemDraft !== savedSystem}
        >
          <h4>System</h4>
          <label>
            System
            <select
              aria-label="System"
              disabled={busy || !can}
              value={systemDraft}
              onChange={(event) => {
                systemTouched.current = true;
                setSystemDraft(event.target.value);
              }}
            >
              <option value="">
                {detectedSystem
                  ? `Detected: ${detectedSystem}`
                  : 'Detected automatically (none yet)'}
              </option>
              {review.recognized_systems.map((system) => (
                <option key={system.id} value={system.name}>
                  {system.name}
                </option>
              ))}
            </select>
          </label>
          <small>{savedSystem ? 'Chosen by you' : 'Detected from the files'}</small>
          {savedSystem && detectedSystem && savedSystem !== detectedSystem && (
            <p className="notice">The detected system is different from the one you chose.</p>
          )}
          <div className="button-row">
            <button
              disabled={busy || !can || systemDraft === savedSystem}
              onClick={() => {
                const previous = review.authority.domain_overrides;
                const payload =
                  previous?.module === item.domain.module &&
                  previous.payload &&
                  typeof previous.payload === 'object' &&
                  !Array.isArray(previous.payload)
                    ? previous.payload
                    : {};
                void update(
                  {
                    change: 'set_domain_overrides',
                    overrides: {
                      module: item.domain.module,
                      schema_version:
                        review.domain_schema_version ??
                        previous?.schema_version ??
                        item.domain.schema_version,
                      payload: systemDraft
                        ? { ...payload, platform: systemDraft, automatic_platform: false }
                        : { ...payload, automatic_platform: true, platform: null },
                    },
                  },
                  'System saved.',
                );
              }}
            >
              Save system
            </button>
          </div>
        </section>
      )}

      <section
        className="identity-section candidate-ledger"
        id="fix-match"
        aria-labelledby="identity-match-heading"
      >
        <h4 id="identity-match-heading">Match</h4>
        <p className="muted">
          A match names the {terms.singular} and lists what it holds. It is separate from the checks
          on your files.
        </p>
        {chosen ? (
          card(chosen, true)
        ) : review.authority.detached ? (
          <div className="metadata-source">
            <p>
              Match detached. Manual details stay as you saved them, and you can{' '}
              {tools.onlineSearch ? 'search for a new match' : 'identify it again'} below at any
              time.
            </p>
            <button
              type="button"
              disabled={busy || !can}
              onClick={() =>
                void update({ change: 'clear_selected_candidate' }, 'Matching is automatic again.')
              }
            >
              Use automatic {terms.singular} matching
            </button>
          </div>
        ) : (
          <p>
            No match is in use. The name comes from{' '}
            {fromFiles ? 'the imported files' : 'what was typed when the entry was added'}.
          </p>
        )}
        {item.music_details?.musicbrainz_release_group_id && mb?.can_acquire && (
          <div className="metadata-source">
            <div className="button-row">
              <button
                type="button"
                disabled={busy || editionsLoading}
                onClick={() => void loadEditions()}
              >
                {editionsLoading
                  ? 'Loading other editions…'
                  : editions
                    ? 'Reload other editions'
                    : 'Browse other editions'}
              </button>
              {editions && (
                <button type="button" onClick={() => setEditions(undefined)}>
                  Hide editions
                </button>
              )}
            </div>
            {editionsError && (
              <p role="alert" className="notice error">
                {editionsError}
              </p>
            )}
            {editions && (
              <>
                {editions.truncated && (
                  <p className="muted">
                    Showing {editions.editions.length} of {editions.total_count} editions in this
                    release group.
                  </p>
                )}
                {editions.editions.length === 0 ? (
                  <p className="muted">
                    No other editions found in this MusicBrainz release group.
                  </p>
                ) : (
                  <ul className="striped-rows">
                    {editions.editions.map((edition) => {
                      const facts = [
                        edition.format,
                        edition.country,
                        edition.date,
                        edition.disc_count > 1
                          ? `${edition.disc_count} discs · ${edition.track_count} tracks`
                          : edition.track_count > 0
                            ? `${edition.track_count} tracks`
                            : undefined,
                        (edition.labels ?? []).join('; ') || undefined,
                        edition.barcode ? `Barcode ${edition.barcode}` : undefined,
                      ].filter(Boolean);
                      return (
                        <li key={edition.release_id} className="source-row">
                          <div>
                            <strong>{edition.title}</strong>
                            {edition.disambiguation && (
                              <span className="muted"> ({edition.disambiguation})</span>
                            )}
                            {edition.is_current && (
                              <span className="identity ok"> Current edition</span>
                            )}
                            {!edition.is_current && edition.matches_disc_id && (
                              <span className="identity ok"> Matches your disc</span>
                            )}
                            {facts.length > 0 && <div className="muted">{facts.join(' · ')}</div>}
                          </div>
                          <div className="button-row">
                            <a
                              className="button-link"
                              href={`https://musicbrainz.org/release/${edition.release_id}`}
                              target="_blank"
                              rel="noopener noreferrer"
                            >
                              Open ↗
                            </a>
                            {!edition.is_current && (
                              <button
                                type="button"
                                disabled={busy || !!pending || !can}
                                onClick={() =>
                                  void acquire(
                                    {
                                      source: 'music_brainz_release',
                                      release_id: edition.release_id,
                                      refresh: true,
                                      adopt: true,
                                    },
                                    { stage: 'metadata' },
                                  )
                                }
                              >
                                Use this edition
                              </button>
                            )}
                          </div>
                        </li>
                      );
                    })}
                  </ul>
                )}
              </>
            )}
          </div>
        )}
        {(others.length > 0 || hiddenCandidates > 0) && (
          <div className="identity-others">
            <h5>Other matches ({others.length})</h5>
            {tools.onlineSearch && (
              <label className="inline-check">
                <input
                  type="checkbox"
                  checked={showOtherCandidates}
                  onChange={(event) => {
                    setShowOtherCandidates(event.target.checked);
                    setCandidateLimit(25);
                  }}
                />
                Show text-search suggestions and earlier results
                {hiddenCandidates ? ` (${hiddenCandidates} hidden)` : ''}
              </label>
            )}
            {others.length > 5 && (
              <SearchInput
                label="Filter these matches"
                value={candidateSearch}
                onChange={(event) => {
                  setCandidateSearch(event.target.value);
                  setCandidateLimit(25);
                }}
                onClear={() => {
                  setCandidateSearch('');
                  setCandidateLimit(25);
                }}
                placeholder={
                  tools.onlineSearch ? 'Title, artist or record ID' : 'Title, system or record ID'
                }
              />
            )}
            {candidateQuery && !matchingOthers.length && (
              <p>No match has that title or record ID.</p>
            )}
            {visibleOthers.map((candidate) => card(candidate, false))}
            {visibleOthers.length < matchingOthers.length && (
              <button onClick={() => setCandidateLimit((value) => value + 25)}>
                Show more matches ({matchingOthers.length - visibleOthers.length} more)
              </button>
            )}
          </div>
        )}
        {tools.onlineSearch &&
          discogsProvider &&
          discogsProvider.availability !== 'inapplicable' && (
            <section className="metadata-source" aria-labelledby="identity-discogs-heading">
              <h5 id="identity-discogs-heading">Supplemental Discogs credits</h5>
              <p className="muted">
                Add release-level and track-level credits, labels, and dates from Discogs alongside
                MusicBrainz. Cover art and disc layout remain controlled by MusicBrainz.
              </p>
              {discogsProvider?.availability === 'unconfigured' && (
                <p className="notice">
                  Discogs is not configured. Add <code>providers.musicbrainz_user_agent</code> or{' '}
                  <code>providers.discogs_token</code> in the server configuration and restart.
                </p>
              )}
              {item.music_details?.discogs_release_id && (
                <div className="button-row">
                  <a
                    className="button-link"
                    href={`https://www.discogs.com/release/${item.music_details.discogs_release_id}`}
                    target="_blank"
                    rel="noopener noreferrer"
                  >
                    Open on Discogs ↗
                  </a>
                  <button
                    type="button"
                    disabled={busy || !!pending || !discogsProvider?.can_acquire}
                    onClick={() =>
                      void acquire(
                        {
                          source: 'discogs_release',
                          release_id: item.music_details!.discogs_release_id!,
                          refresh: true,
                          explicit_link: false,
                        },
                        { stage: 'metadata' },
                      )
                    }
                  >
                    {item.music_details.discogs_fetched
                      ? 'Refresh Discogs credits'
                      : 'Fetch Discogs credits'}
                  </button>
                  <button
                    type="button"
                    disabled={busy || !!pending || !can}
                    onClick={() =>
                      void update({ change: 'clear_discogs_link' }, 'Discogs match detached.')
                    }
                  >
                    Detach Discogs
                  </button>
                </div>
              )}
              <div className="button-row">
                <label>
                  Discogs release URL or ID
                  <input
                    type="text"
                    value={discogsDraft}
                    placeholder="https://www.discogs.com/release/…"
                    disabled={busy || !!pending || !discogsProvider?.can_acquire}
                    onChange={(event) => setDiscogsDraft(event.target.value)}
                  />
                </label>
                <button
                  type="button"
                  disabled={
                    busy || !!pending || !discogsProvider?.can_acquire || !discogsDraft.trim()
                  }
                  onClick={() =>
                    void acquire(
                      {
                        source: 'discogs_release',
                        release_id: discogsDraft.trim(),
                        refresh: true,
                        explicit_link: true,
                      },
                      { stage: 'metadata' },
                    )
                  }
                >
                  Link &amp; fetch
                </button>
              </div>
            </section>
          )}
        {!!review.catalog_sources.length && (
          <div className="metadata-source">
            <h5>Game catalog matches</h5>
            {review.catalog_sources.map((source) => (
              <div className="source-row" key={source.observation_id}>
                <span>
                  {source.label}
                  {source.current ? ' · current source' : ' · earlier source'}
                </span>
                <button
                  disabled={busy || !!pending || !can}
                  onClick={() => void applyCatalog(source)}
                >
                  Use this catalog’s name
                </button>
              </div>
            ))}
          </div>
        )}
        {tools.catalogIdentification && (
          <section id="fix-game" aria-label="Game identification" className="metadata-source">
            <h5>Identify from your game catalogs</h5>
            <button
              disabled={busy || !!gameJobs.length || !can || !item.captures.length}
              onClick={() => void identifyGame()}
            >
              {gameJobs.length ? 'Identifying game…' : 'Identify game'}
            </button>
            {gameWork.map((job) => (
              <div key={job.id}>
                <p>
                  {presentationLabel(job.state)} · {presentationLabel(job.phase)}
                </p>
                {job.error && <p role="alert">{job.error}</p>}
                {activeStates.has(job.state) && (
                  <button
                    disabled={busy}
                    onClick={() =>
                      void request(`/jobs/${job.id}`, { method: 'DELETE' }).catch(report)
                    }
                  >
                    Cancel identification
                  </button>
                )}
                {job.retryable && (
                  <button
                    disabled={busy}
                    onClick={() =>
                      void request<{ job_id: string }>(`/jobs/${job.id}/retry`, { method: 'POST' })
                        .then((result) => {
                          sessionStorage.setItem(
                            `collector.game-identification.${userId}.${item.id}`,
                            JSON.stringify([result.job_id]),
                          );
                          setGameJobs([result.job_id]);
                        })
                        .catch(report)
                    }
                  >
                    Retry identification
                  </button>
                )}
              </div>
            ))}
            {review.identification && (
              <>
                <p>Result: {presentationLabel(review.identification.status)}</p>
                {review.identification.inspections.map((value) => (
                  <p key={value.file_id}>
                    {presentationLabel(value.status)}: {value.reason}
                  </p>
                ))}
                {review.identification.limitations.map((reason) => (
                  <p key={reason}>{reason}</p>
                ))}
              </>
            )}
          </section>
        )}
      </section>

      {tools.onlineSearch && (
        <section
          id="fix-search"
          aria-labelledby="identity-search-heading"
          className="identity-section metadata-source metadata-search"
        >
          <h4 id="identity-search-heading">Search MusicBrainz</h4>
          <label>
            Search method
            <select
              aria-label="Search method"
              disabled={busy || !!pending || !mb?.can_acquire}
              value={lookupId}
              onChange={(event) => {
                const next = event.target.value;
                const choice = review.lookup_choices.find((value) => value.id === next);
                setLookupId(next);
                if (choice) {
                  setLookupKind(choice.kind);
                  setLookupValue(choice.value);
                } else if (next === 'custom-release') {
                  setLookupKind('release_id');
                  setLookupValue('');
                } else if (next === 'custom-disc') {
                  setLookupKind('disc_id');
                  setLookupValue('');
                } else if (next === 'custom-search') {
                  setLookupKind('search');
                  setLookupValue('');
                }
              }}
            >
              {review.lookup_choices.map((choice) => (
                <option key={choice.id} value={choice.id}>
                  {choice.label}
                  {choice.recommended ? ' (recommended)' : ''}
                </option>
              ))}
              <option value="custom-search">Enter another search</option>
              <option value="custom-release">Enter a MusicBrainz release URL or ID</option>
              <option value="custom-disc">Enter a MusicBrainz disc ID</option>
            </select>
          </label>
          {lookupId.startsWith('custom-') && (
            <>
              <label>
                Lookup type
                <select
                  aria-label="Lookup type"
                  value={lookupKind}
                  onChange={(event) => {
                    setLookupKind(event.target.value as LookupKind);
                    setLookupValue('');
                  }}
                >
                  <option value="search">Search text</option>
                  <option value="release_id">MusicBrainz release URL or ID</option>
                  <option value="disc_id">MusicBrainz disc ID</option>
                </select>
              </label>
              <label>
                Search value
                <input
                  value={lookupValue}
                  placeholder={
                    lookupKind === 'release_id'
                      ? 'https://musicbrainz.org/release/… or MBID'
                      : undefined
                  }
                  onChange={(event) => setLookupValue(event.target.value)}
                />
              </label>
            </>
          )}
          <label className="inline-check">
            <input
              type="checkbox"
              checked={forceRefresh}
              onChange={(event) => setForceRefresh(event.target.checked)}
            />{' '}
            Look up again
          </label>
          <button
            className="primary"
            disabled={busy || !!pending || !mb?.can_acquire || !lookupValue.trim()}
            onClick={() => void startLookup()}
          >
            {lookupKind === 'search' ? 'Find possible albums' : 'Look up all album tracks'}
          </button>
          {mb?.availability === 'unconfigured' && (
            <p className="notice">MusicBrainz lookup is not configured.</p>
          )}
          <DigitalAlbumMatching
            userId={userId}
            item={item}
            metadataRevision={review.revision}
            artworkAvailable={!!caa?.can_acquire}
            disabled={busy || !!pending || !can}
            onError={report}
            onArtwork={(release_id) =>
              acquire(
                { source: 'cover_art_release', release_id, image_id: null },
                { stage: 'artwork_listing' },
              )
            }
            onChoose={(job_id, release_id, assignments) =>
              acquire(
                { source: 'digital_album_choice', job_id, release_id, assignments },
                { stage: 'metadata' },
              )
            }
          />
        </section>
      )}

      <IdentityCover
        item={item}
        chosen={review.authority.artwork_choice ?? null}
        canUpdate={can}
        busy={busy || lookupRunning}
        setBusy={setBusy}
        onChoose={(asset, text) =>
          update(
            asset
              ? { change: 'set_artwork_choice', asset_id: asset }
              : { change: 'clear_artwork_choice' },
            text,
          )
        }
        onChanged={(next) => callbacks.current.onChanged(next)}
        onError={report}
        onNotice={(text) => setFeedback({ kind: 'success', text })}
        onSessionExpired={() => callbacks.current.onSessionExpired()}
      >
        {!!artworkOptions.length && (
          <div key={artworkListing?.jobId} className="artwork-options">
            <h5>Covers found online</h5>
            {artworkOptions.map((option) => (
              <ProviderArtwork
                key={`${option.snapshot_id}/${option.image_id}`}
                itemId={item.id}
                option={option}
                disabled={busy || !!pending || !caa?.can_acquire}
                onSelect={() => {
                  void acquire(
                    {
                      source: 'cover_art_release',
                      release_id: option.release_id,
                      image_id: option.image_id,
                    },
                    { stage: 'artwork_image' },
                  );
                }}
              />
            ))}
          </div>
        )}
        {tools.otherReleaseCovers && (
          <details className="identity-other-release">
            <summary>Use a cover from another release</summary>
            <label>
              MusicBrainz release ID
              <input
                value={artworkRelease}
                disabled={busy || !!pending || !can}
                onChange={(event) => setArtworkRelease(event.target.value)}
              />
            </label>
            <button
              disabled={busy || !!pending || !can || !caa?.can_acquire || !artworkRelease.trim()}
              onClick={() =>
                void acquire(
                  {
                    source: 'cover_art_release',
                    release_id: artworkRelease.trim(),
                    image_id: null,
                  },
                  { stage: 'artwork_listing' },
                )
              }
            >
              Find covers for that release
            </button>
          </details>
        )}
      </IdentityCover>
    </section>
  );
}
