import React, {
  useEffect,
  useRef,
  useState,
  api,
  useOperationScope,
  isApiRequestError,
  requestErrorMessage,
  retainUnchanged,
  getApiIdentity,
} from '@collector/runtime';
import type { components } from '../generated/api';
import { presentationLabel } from '../shared/presentation-labels';

// Settings → This collection → Game catalogs, for one game collection:
// upload DAT catalogs, check what was detected, import and activate them.
// Catalog routes are server administration, so this ships in
// administration.js (exported from administration.tsx). Owned by chunk S2.

type Feedback = { kind: 'success' | 'error'; text: string };
type CatalogSource = components['schemas']['CatalogSourceView'];
type CatalogPage = components['schemas']['Page_CatalogSnapshotStatus'];
type CatalogStatus = components['schemas']['CatalogSnapshotStatus'];
type JobView = components['schemas']['JobView'];

const datVariants: Record<string, string> = {
  'org.junk.game.raw-bytes': 'Raw file bytes',
  'org.junk.game.nes.ines-payload': 'NES headerless payload',
  'org.junk.game.n64.z64-big-endian': 'N64 big-endian z64',
  'org.junk.game.snes.headerless-payload': 'SNES headerless payload',
  'org.junk.game.pce.hucard-payload': 'PC Engine HuCard payload',
  'org.junk.game.cd.raw-2352-track': 'Redump CD raw 2352-byte tracks',
};
const terminal = new Set<JobView['state']>(['completed', 'failed', 'cancelled']);
function uploadKey(upload: components['schemas']['UploadedDatCatalog']) {
  return JSON.stringify([upload.digest.hex, upload.metadata]);
}
function snapshotObservation(status: CatalogStatus) {
  return status.snapshot.parsed_observation as unknown as {
    system?: string;
    catalog?: string;
    version?: string;
    game_count?: number;
    document_name?: string;
    description?: string;
    byte_domain?: string;
    preview_entries?: { label: string; files: string[] }[];
  };
}

export default function GameCatalogs({
  collection,
  onSessionExpired,
}: {
  collection: string;
  onSessionExpired: () => void;
}) {
  const panel = useRef<HTMLElement>(null);
  const [feedback, setFeedback] = useState<Feedback>();
  const [busy, setBusy] = useState(false);
  const [catalogSources, setCatalogSources] = useState<CatalogSource[]>([]);
  const [catalogSourcesLoaded, setCatalogSourcesLoaded] = useState(false);
  const [catalogSourcesError, setCatalogSourcesError] = useState('');
  const [catalogSourcesRevision, setCatalogSourcesRevision] = useState(0);
  const catalogCollection = collection;
  const [catalogSource, setCatalogSource] = useState('');
  const [snapshots, setSnapshots] = useState<CatalogStatus[]>([]);
  const [loadedSnapshotCollection, setLoadedSnapshotCollection] = useState('');
  const [snapshotCursor, setSnapshotCursor] = useState<string | null>(null);
  const [snapshotLoading, setSnapshotLoading] = useState(false);
  const [catalogJobId, setCatalogJobId] = useState('');
  const [catalogJobCollection, setCatalogJobCollection] = useState('');
  const [catalogJob, setCatalogJob] = useState<JobView>();
  const catalogReady =
    !!catalogCollection &&
    catalogSourcesLoaded &&
    !catalogSourcesError &&
    catalogSources.length > 0;
  // Files picked but not yet sent to be checked. Once checked, the server
  // holds them and the preview (kept for this tab) names them, so nothing is
  // left to lose; the picker is emptied (`fileInput` gives it a fresh key).
  const [uploadFiles, setUploadFiles] = useState<File[]>([]);
  const [fileInput, setFileInput] = useState(0);
  const [uploadPreview, setUploadPreview] =
    useState<components['schemas']['CatalogUploadPreview']>();
  const [uploadPreviewCollection, setUploadPreviewCollection] = useState('');
  const [catalogImportJobs, setCatalogImportJobs] = useState<string[]>([]);
  const [catalogWorkJobs, setCatalogWorkJobs] = useState<JobView[]>([]);
  const [catalogImportKeys, setCatalogImportKeys] = useState<Record<string, string>>({});
  const uploadWrites = useOperationScope(catalogCollection);
  const userId = getApiIdentity()?.user_id || '';
  const uploadDraftKey = `collector:dat-upload:${userId}:${collection}`;
  useEffect(() => {
    if (!userId) return;
    try {
      const draft = JSON.parse(sessionStorage.getItem(uploadDraftKey) || 'null');
      if (draft) {
        setCatalogJobId(draft.job || '');
        setCatalogJobCollection(draft.collection || '');
        setUploadPreview(draft.preview);
        setUploadPreviewCollection(draft.previewCollection || '');
        setCatalogImportKeys(draft.keys || {});
        setCatalogImportJobs(draft.jobs || []);
      }
    } catch {}
  }, [uploadDraftKey]);
  useEffect(() => {
    if (userId)
      sessionStorage.setItem(
        uploadDraftKey,
        JSON.stringify({
          job: catalogJobId,
          collection: catalogJobCollection,
          preview: uploadPreview,
          previewCollection: uploadPreviewCollection,
          keys: catalogImportKeys,
          jobs: catalogImportJobs,
        }),
      );
  }, [
    uploadDraftKey,
    catalogJobId,
    catalogJobCollection,
    uploadPreview,
    uploadPreviewCollection,
    catalogImportKeys,
    catalogImportJobs,
  ]);
  const snapshotPages = useRef(1);
  const snapshotReadVersion = useRef(0);
  const catalogScope = useRef(catalogCollection);
  catalogScope.current = catalogCollection;
  function fail(error: unknown) {
    if (isApiRequestError(error) && error.code === 'unauthenticated') {
      onSessionExpired();
      return;
    }
    setFeedback({
      kind: 'error',
      text: requestErrorMessage(error, 'This needs a server administrator.'),
    });
  }
  useEffect(() => {
    const controller = new AbortController();
    setCatalogSourcesError('');
    setCatalogSourcesLoaded(false);
    api<CatalogSource[]>('/admin/catalog-sources', { signal: controller.signal })
      .then((value) => {
        if (controller.signal.aborted) return;
        setCatalogSources(value);
        setCatalogSource((current) =>
          value.some((source) => source.id === current) ? current : value[0]?.id || '',
        );
        setCatalogSourcesLoaded(true);
      })
      .catch((error) => {
        if (controller.signal.aborted) return;
        setCatalogSourcesError(requestErrorMessage(error));
        if (isApiRequestError(error) && error.code === 'unauthenticated') onSessionExpired();
      });
    return () => controller.abort();
  }, [catalogSourcesRevision]);
  useEffect(() => {
    snapshotPages.current = 1;
    if (!catalogCollection) {
      setSnapshots([]);
      setSnapshotCursor(null);
      setLoadedSnapshotCollection('');
      setSnapshotLoading(false);
      return;
    }
    const controller = new AbortController();
    void reloadSnapshots(catalogCollection, controller.signal).catch((error) => {
      if (!controller.signal.aborted) fail(error);
    });
    return () => controller.abort();
  }, [catalogCollection]);
  useEffect(() => {
    if (!catalogJobId || !catalogJobCollection) return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      try {
        const job = await api<JobView>(`/jobs/${catalogJobId}`, { signal: controller.signal });
        if (controller.signal.aborted) return;
        setCatalogJob((current) => retainUnchanged(current, job));
        if (job.state === 'completed' && catalogScope.current === catalogJobCollection)
          await reloadSnapshots(catalogJobCollection, controller.signal, true);
        if (!terminal.has(job.state)) timer = setTimeout(poll, 1200);
      } catch (error) {
        if (!controller.signal.aborted) fail(error);
      }
    }
    void poll();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [catalogJobId, catalogJobCollection]);
  async function reloadSnapshots(
    collectionId = catalogCollection,
    signal?: AbortSignal,
    background = false,
  ) {
    if (!collectionId || catalogScope.current !== collectionId) return;
    const version = background ? snapshotReadVersion.current : ++snapshotReadVersion.current;
    const pageCount = snapshotPages.current;
    const isCurrent = () =>
      !signal?.aborted &&
      catalogScope.current === collectionId &&
      version === snapshotReadVersion.current;
    if (!background) setSnapshotLoading(true);
    try {
      const items: CatalogStatus[] = [];
      let cursor: string | null = null;
      for (let index = 0; index < pageCount; index++) {
        const query = new URLSearchParams({ limit: '50' });
        if (cursor) query.set('cursor', cursor);
        const page: CatalogPage = await api(
          `/admin/collections/${collectionId}/catalog-snapshots?${query}`,
          { signal },
        );
        if (!isCurrent()) return;
        items.push(...page.items);
        cursor = page.next_cursor ?? null;
        if (!cursor) break;
      }
      if (!isCurrent() || pageCount !== snapshotPages.current) return;
      setSnapshots((current) => retainUnchanged(current, items));
      setSnapshotCursor(cursor);
      setLoadedSnapshotCollection(collectionId);
    } finally {
      if (!background && isCurrent()) setSnapshotLoading(false);
    }
  }
  async function moreSnapshots() {
    if (
      !catalogCollection ||
      loadedSnapshotCollection !== catalogCollection ||
      !snapshotCursor ||
      snapshotLoading
    )
      return;
    const scope = catalogCollection;
    const version = ++snapshotReadVersion.current;
    const isCurrent = () =>
      catalogScope.current === scope && snapshotReadVersion.current === version;
    setSnapshotLoading(true);
    try {
      const page = await api<CatalogPage>(
        `/admin/collections/${scope}/catalog-snapshots?limit=50&cursor=${encodeURIComponent(snapshotCursor)}`,
      );
      if (!isCurrent()) return;
      snapshotPages.current++;
      setSnapshots((current) => [
        ...current,
        ...page.items.filter(
          (value) => !current.some((previous) => previous.snapshot.id === value.snapshot.id),
        ),
      ]);
      setSnapshotCursor(page.next_cursor ?? null);
    } catch (error) {
      if (isCurrent()) fail(error);
    } finally {
      if (isCurrent()) setSnapshotLoading(false);
    }
  }
  async function importCatalog() {
    if (!catalogCollection || !catalogSource) return;
    setBusy(true);
    setFeedback(undefined);
    try {
      const accepted = await api<{ job_id: string }>(
        `/admin/collections/${catalogCollection}/catalog-snapshots`,
        { method: 'POST', body: JSON.stringify({ source: catalogSource }) },
      );
      setCatalogJobId(accepted.job_id);
      setCatalogJobCollection(catalogCollection);
      setCatalogJob(undefined);
      setFeedback({ kind: 'success', text: 'Catalog import started.' });
    } catch (error) {
      fail(error);
    } finally {
      setBusy(false);
    }
  }
  async function uploadCatalogFile() {
    if (!catalogCollection || !uploadFiles.length) return;
    const scope = catalogCollection;
    setBusy(true);
    setFeedback(undefined);
    setUploadPreview(undefined);
    await uploadWrites.run(
      async (attempt) => {
        const form = new FormData();
        for (const file of uploadFiles) {
          if (file.size > 64 * 1024 * 1024) throw new Error('Upload files up to 64 MiB each.');
          form.append('files', file, file.name);
        }
        return api<components['schemas']['CatalogUploadPreview']>(
          `/admin/collections/${scope}/catalog-upload/inspect`,
          { method: 'POST', body: form, signal: attempt.signal },
        );
      },
      {
        success: (preview) => {
          setUploadFiles([]);
          setFileInput((value) => value + 1);
          setUploadPreview(preview);
          setUploadPreviewCollection(scope);
          setCatalogImportKeys(
            Object.fromEntries(
              preview.entries
                .filter((e) => e.upload)
                .map((e) => [uploadKey(e.upload!), crypto.randomUUID()]),
            ),
          );
        },
        failure: fail,
        settled: () => setBusy(false),
      },
    );
  }
  async function importDetectedCatalogs() {
    if (!uploadPreview || uploadPreviewCollection !== catalogCollection) return;
    setBusy(true);
    const scope = catalogCollection;
    await uploadWrites.run(
      async (attempt) => {
        const jobs: string[] = [];
        for (const entry of uploadPreview.entries) {
          if (!entry.upload) continue;
          const result = await api<{ job_id: string }>(
            `/admin/collections/${scope}/catalog-upload/accept`,
            {
              method: 'POST',
              headers: { 'Idempotency-Key': catalogImportKeys[uploadKey(entry.upload)] },
              body: JSON.stringify(entry.upload),
              signal: attempt.signal,
            },
          );
          jobs.push(result.job_id);
        }
        return jobs;
      },
      {
        success: (jobs) => {
          setCatalogImportJobs(jobs);
          setFeedback({
            kind: 'success',
            text: 'Catalog imports started. Activate them below when they finish.',
          });
        },
        failure: fail,
        settled: () => setBusy(false),
      },
    );
  }
  useEffect(() => {
    if (!catalogImportJobs.length) return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    let published = '';
    async function poll() {
      try {
        const jobs = await Promise.all(
          catalogImportJobs.map((id) => api<JobView>(`/jobs/${id}`, { signal: controller.signal })),
        );
        if (controller.signal.aborted) return;
        setCatalogWorkJobs((current) => retainUnchanged(current, jobs));
        const completed = jobs
          .filter((job) => job.state === 'completed')
          .map((job) => job.id)
          .join(',');
        if (completed !== published) {
          await reloadSnapshots(uploadPreviewCollection, controller.signal, true);
          if (controller.signal.aborted) return;
          published = completed;
        }
        const failed = jobs.filter((j) => j.state === 'failed' || j.state === 'cancelled');
        if (failed.length)
          setFeedback((current) =>
            retainUnchanged(current, {
              kind: 'error',
              text: `${failed.length} catalog tasks failed or were cancelled.`,
            }),
          );
        if (jobs.some((j) => !['completed', 'failed', 'cancelled'].includes(j.state)))
          timer = setTimeout(poll, 1000);
      } catch (error) {
        if (!controller.signal.aborted) {
          fail(error);
          timer = setTimeout(poll, 2500);
        }
      }
    }
    void poll();
    return () => {
      controller.abort();
      if (timer) clearTimeout(timer);
    };
  }, [catalogImportJobs, uploadPreviewCollection]);

  async function activateCatalog(status: CatalogStatus) {
    setBusy(true);
    setFeedback(undefined);
    try {
      const activated = await api<CatalogStatus>(
        `/admin/collections/${catalogCollection}/catalog-snapshots/${status.snapshot.id}/active`,
        { method: 'PUT', body: JSON.stringify({ snapshot_id: status.snapshot.id }) },
      );
      if (activated.identification_job_id) {
        setUploadPreviewCollection(catalogCollection);
        setCatalogImportJobs((current) => [
          ...new Set([...current, activated.identification_job_id!]),
        ]);
      }
      await reloadSnapshots().catch((error) => {
        throw new Error(
          `Catalog activated. Listing refresh failed: ${requestErrorMessage(error)} Reload the catalog list.`,
        );
      });
      setFeedback({
        kind: 'success',
        text: 'Catalog activated. Existing games will be re-identified.',
      });
    } catch (error) {
      fail(error);
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="embedded-panel">
      <section ref={panel} data-unsaved={!!uploadFiles.length} aria-busy={busy}>
        <section className="game-catalogs" aria-label="Game DAT catalogs">
          <p>Catalogs identify games by checksum. Upload one, check it, then activate it.</p>
          <details>
            <summary>Download a game catalog manually</summary>
            <ol>
              <li>
                Open{' '}
                <a href="https://datomatic.no-intro.org/" target="_blank" rel="noreferrer">
                  No-Intro DAT-o-MATIC
                </a>{' '}
                for cartridges or{' '}
                <a href="https://redump.info/downloads" target="_blank" rel="noreferrer">
                  Redump downloads
                </a>{' '}
                for discs. No-Intro’s{' '}
                <a
                  href="https://wiki.no-intro.org/index.php?title=Database_Navigation_Guide"
                  target="_blank"
                  rel="noreferrer"
                >
                  download guide
                </a>{' '}
                explains how to find files.
              </li>
              <li>Upload the DAT files, or ZIPs of them (up to 64 MiB each).</li>
              <li>Import the recognized catalogs, then activate them.</li>
            </ol>
          </details>
          <form
            onSubmit={(event) => {
              event.preventDefault();
              void uploadCatalogFile();
            }}
            aria-label="Upload game DAT"
          >
            <label>
              DAT or ZIP files
              <input
                key={fileInput}
                type="file"
                multiple
                accept=".dat,.xml,.zip"
                disabled={busy || !catalogCollection}
                onChange={(event) => {
                  setUploadFiles(Array.from(event.target.files || []));
                  setUploadPreview(undefined);
                }}
              />
            </label>
            <button
              className="primary"
              disabled={busy || !catalogCollection || !uploadFiles.length}
            >
              Detect catalogs
            </button>
          </form>
          {uploadPreview && uploadPreviewCollection === catalogCollection && (
            <section aria-label="Detected catalogs">
              <h4>Detected catalogs</h4>
              {uploadPreview.entries.map((entry, index) => (
                <div className="catalog-snapshot" key={index}>
                  <div>
                    <strong>{entry.name}</strong>
                    <p>
                      {entry.detection.system?.name || 'System not recognized'} ·{' '}
                      {entry.detection.catalog || 'Unknown catalog'} · {entry.detection.version}
                    </p>
                    <p>
                      {entry.detection.dialect} · {presentationLabel(entry.detection.status)}
                    </p>
                    {entry.detection.reasons.map((reason) => (
                      <p key={reason}>{reason}</p>
                    ))}
                    {entry.corrections.length > 0 && (
                      <details>
                        <summary>Resolve conflicting detected systems</summary>
                        <label>
                          Catalog system
                          <select
                            aria-label="Catalog system"
                            value={entry.upload?.metadata.system || ''}
                            onChange={(event) => {
                              const upload = entry.corrections.find(
                                (value) => value.metadata.system === event.target.value,
                              );
                              setUploadPreview((current) =>
                                current
                                  ? {
                                      ...current,
                                      entries: current.entries.map((value, i) =>
                                        i === index ? { ...value, upload } : value,
                                      ),
                                    }
                                  : current,
                              );
                              if (upload)
                                setCatalogImportKeys((current) => ({
                                  ...current,
                                  [uploadKey(upload)]:
                                    current[uploadKey(upload)] || crypto.randomUUID(),
                                }));
                            }}
                          >
                            <option value="">Choose a system</option>
                            {entry.corrections.map((value) => (
                              <option key={value.metadata.system} value={value.metadata.system}>
                                {value.metadata.system}
                              </option>
                            ))}
                          </select>
                        </label>
                      </details>
                    )}
                  </div>
                </div>
              ))}
              {uploadPreview.ignored.length > 0 && (
                <p>Skipped non-DAT files: {uploadPreview.ignored.join(', ')}</p>
              )}
              <button
                disabled={busy || !uploadPreview.entries.some((entry) => entry.upload)}
                onClick={() => void importDetectedCatalogs()}
              >
                Import recognized catalogs
              </button>
            </section>
          )}

          {catalogWorkJobs.length > 0 && (
            <section aria-label="Catalog work">
              <h4>Catalog work</h4>
              {catalogWorkJobs.map((job) => (
                <div key={job.id}>
                  <p>
                    {job.kind === 'game_catalog_scan'
                      ? 'Identify existing games'
                      : 'Import catalog'}
                    : {presentationLabel(job.state)} · {presentationLabel(job.phase)}
                  </p>
                  {job.error && <p role="alert">{job.error}</p>}
                  {!terminal.has(job.state) && (
                    <button
                      onClick={() =>
                        void api(`/jobs/${job.id}`, { method: 'DELETE' })
                          .then(() => setCatalogImportJobs((ids) => [...ids]))
                          .catch(fail)
                      }
                    >
                      Cancel
                    </button>
                  )}
                  {job.state === 'failed' && (
                    <button
                      onClick={() =>
                        void api(`/jobs/${job.id}/retry`, { method: 'POST' })
                          .then(() => setCatalogImportJobs((ids) => [...ids]))
                          .catch(fail)
                      }
                    >
                      Retry
                    </button>
                  )}
                </div>
              ))}
            </section>
          )}
          <details>
            <summary>Import a server-configured catalog</summary>
            {!catalogSourcesLoaded && !catalogSourcesError && (
              <p role="status">Loading configured DAT sources…</p>
            )}
            {catalogSourcesError && (
              <p role="alert" className="notice error">
                {catalogSourcesError}{' '}
                <button onClick={() => setCatalogSourcesRevision((value) => value + 1)}>
                  Retry sources
                </button>
              </p>
            )}
            {catalogSourcesLoaded && !catalogSourcesError && !catalogSources.length && (
              <p className="notice">
                No catalogs are configured on the server. Upload a DAT file above instead.
              </p>
            )}
            {catalogSourcesLoaded && !catalogSourcesError && !!catalogSources.length && (
              <label>
                Configured source
                <select
                  aria-label="Configured source"
                  value={catalogSource}
                  disabled={busy}
                  onChange={(event) => setCatalogSource(event.target.value)}
                >
                  {catalogSources.map((value) => (
                    <option key={value.id} value={value.id}>
                      {value.id} · {value.system} · {value.byte_domain} v{value.byte_domain_version}
                    </option>
                  ))}
                </select>
              </label>
            )}
            {catalogReady && (
              <button disabled={busy || !catalogSource} onClick={() => void importCatalog()}>
                Import catalog
              </button>
            )}
          </details>
          <p>Activating a catalog re-identifies existing games. Progress appears in Activity.</p>
          {catalogCollection && (
            <>
              <button disabled={snapshotLoading} onClick={() => void reloadSnapshots().catch(fail)}>
                Refresh catalogs
              </button>
              {catalogJob && catalogJobCollection === catalogCollection && (
                <p role={catalogJob.state === 'failed' ? 'alert' : 'status'}>
                  Catalog import: {presentationLabel(catalogJob.state)} ·{' '}
                  {presentationLabel(catalogJob.phase)}
                  {catalogJob.error && ` · ${catalogJob.error}`}
                </p>
              )}
              <div>
                {loadedSnapshotCollection === catalogCollection &&
                  snapshots.map((status) => {
                    const observation = snapshotObservation(status);
                    return (
                      <div className="catalog-snapshot" key={status.snapshot.id}>
                        <span>
                          <strong>
                            {observation.catalog || 'DAT catalog'}{' '}
                            {observation.version || 'unversioned'}
                          </strong>
                          <small>
                            {observation.system || 'unknown system'} ·{' '}
                            {observation.game_count ?? '?'} rows ·{' '}
                            {status.snapshot.bytes.toLocaleString()} bytes
                          </small>
                          <small>{observation.document_name}</small>
                          {status.inactive_reason && <p>{status.inactive_reason}</p>}
                          <small>
                            Byte variant:{' '}
                            {datVariants[observation.byte_domain || ''] ||
                              observation.byte_domain ||
                              'Unknown'}
                          </small>
                          {!!observation.preview_entries?.length && (
                            <details>
                              <summary>
                                Preview (first {observation.preview_entries.length} entries)
                              </summary>
                              {observation.preview_entries!.map((entry, index) => (
                                <p key={index}>
                                  <strong>{entry.label}</strong> — {entry.files.join(', ')}
                                </p>
                              ))}
                            </details>
                          )}
                        </span>
                        <details>
                          <summary>Technical details</summary>
                          <p>Catalog ID: {status.snapshot.id}</p>
                          <p>
                            {status.snapshot.digest.algorithm.toUpperCase()}{' '}
                            {status.snapshot.digest.hex}
                          </p>
                        </details>
                        <button
                          disabled={busy || status.active || !!status.inactive_reason}
                          onClick={() => void activateCatalog(status)}
                        >
                          {status.active ? 'Active' : 'Activate'}
                        </button>
                      </div>
                    );
                  })}
              </div>
              {snapshotLoading && <p role="status">Loading catalogs…</p>}
              {loadedSnapshotCollection === catalogCollection && snapshotCursor && (
                <button disabled={snapshotLoading} onClick={() => void moreSnapshots()}>
                  More catalog versions
                </button>
              )}
            </>
          )}
        </section>
        {feedback && (
          <p
            role={feedback.kind === 'error' ? 'alert' : 'status'}
            className={`notice ${feedback.kind === 'error' ? 'error' : ''}`}
          >
            {feedback.text}
          </p>
        )}
      </section>
    </div>
  );
}
