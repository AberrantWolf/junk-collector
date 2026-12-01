import { presentationLabel } from '../shared/presentation-labels';
import { manualImportStep } from '../shared/import-step';
import { uploadPackage, type UploadProgress } from './package-upload';
import { WorkProgress, UploadMeter } from '../shared/work-progress';
import React, {
  useEffect,
  useState,
  useRef,
  api,
  isApiRequestError,
  requestErrorMessage,
} from '@collector/runtime';
import type { components } from '../generated/api';

type Item = components['schemas']['PresentedItem'];
type ImportView = components['schemas']['ImportView'];
type JobView = components['schemas']['JobView'];
type Association = components['schemas']['CaptureAssociation'];
// One manual import (an upload not started from Add), finished from its
// work in Activity: resume the upload, review it and save its originals.
type Props = {
  initialImportId: string;
  item: Item;
  onPublished: (item: Item) => void;
  onError: (error: unknown) => void;
};

const terminal = new Set<JobView['state']>(['completed', 'failed', 'cancelled']);

// Earlier releases kept the shown import's id under `collector.import.<entry>`;
// nothing reads it now. Only this page wrote it, so it is removed the first
// time this page's file loads.
try {
  for (const key of Object.keys(localStorage))
    if (key.startsWith('collector.import.')) localStorage.removeItem(key);
} catch {
  /* Storage may be blocked; the keys are harmless. */
}

function percent(done: number, total: number) {
  return total ? Math.min(100, Math.round((done / total) * 100)) : 100;
}
function jobsChanged() {
  window.dispatchEvent(new Event('collector-jobs-updated'));
}

async function waitForJob(id: string, onProgress: (job: JobView) => void, signal: AbortSignal) {
  for (;;) {
    signal.throwIfAborted();
    const job = await api<JobView>(`/jobs/${id}`, { signal });
    signal.throwIfAborted();
    onProgress(job);
    if (terminal.has(job.state)) {
      if (job.state === 'failed')
        throw new Error(job.error || job.limitation || 'The background job failed.');
      if (job.state === 'cancelled') throw new Error('The background job was cancelled.');
      return job;
    }
    await new Promise((resolve) => setTimeout(resolve, 2000));
  }
}

export default function ImportWorkspace({ initialImportId, item, onPublished, onError }: Props) {
  const [busy, setBusy] = useState(false);
  const [analysisError, setAnalysisError] = useState('');
  const [analysisPollRevision, setAnalysisPollRevision] = useState(0);
  const lifecycle = useRef(new AbortController());
  const [uploadProgress, setUploadProgress] = useState<UploadProgress>();
  const [activity, setActivity] = useState('');
  async function request<T = unknown>(path: string, init: RequestInit = {}): Promise<T> {
    const signal = lifecycle.current.signal;
    signal.throwIfAborted();
    const value = await api<T>(path, { ...init, signal });
    signal.throwIfAborted();
    return value;
  }
  function report(error: unknown) {
    if (!lifecycle.current.signal.aborted) onError(error);
  }
  function finish() {
    if (!lifecycle.current.signal.aborted) {
      setBusy(false);
      setUploadProgress(undefined);
      setActivity('');
    }
  }
  useEffect(() => {
    if (!uploadProgress) return;
    const warn = (event: BeforeUnloadEvent) => {
      event.preventDefault();
      event.returnValue = '';
    };
    window.addEventListener('beforeunload', warn);
    return () => window.removeEventListener('beforeunload', warn);
  }, [!!uploadProgress]);
  useEffect(() => {
    lifecycle.current = new AbortController();
    return () => {
      lifecycle.current.abort();
      setBusy(false);
    };
  }, [item.id]);
  const [files, setFiles] = useState<File[]>([]);
  const [record, setRecord] = useState<ImportView>();
  const [job, setJob] = useState<JobView>();
  const [editingReview, setEditingReview] = useState(false);
  const checkingFiles = uploadProgress?.phase === 'checking';
  const [conflict, setConflict] = useState('');
  const [itemRevision, setItemRevision] = useState(item.revision);
  const [identity, setIdentity] = useState('unidentified');
  const [attach, setAttach] = useState(true);
  const [specimen, setSpecimen] = useState('');
  const [component, setComponent] = useState('');
  const [carrier, setCarrier] = useState('');
  const selectedSpecimen = item.specimens.find((value) => value.id === specimen);
  const selectedComponent = selectedSpecimen?.components.find((value) => value.id === component);
  const total =
    record?.files.reduce((sum, file) => sum + file.bytes, 0) ||
    files.reduce((sum, file) => sum + file.size, 0);
  const done = record?.files.reduce((sum, file) => sum + file.received_bytes, 0) || 0;
  const candidates = record?.candidates || [];

  useEffect(() => {
    const id = initialImportId;
    if (id) request<ImportView>(`/imports/${id}`).then(setRecord).catch(report);
  }, [initialImportId]);
  useEffect(() => {
    setItemRevision(item.revision);
  }, [item.revision]);
  useEffect(() => {
    const refresh = () => {
      if (record) request<ImportView>(`/imports/${record.id}`).then(setRecord).catch(report);
    };
    window.addEventListener('online', refresh);
    window.addEventListener('collector-jobs-updated', refresh);
    return () => {
      window.removeEventListener('online', refresh);
      window.removeEventListener('collector-jobs-updated', refresh);
    };
  }, [record?.id]);

  async function resume() {
    if (!record) return;
    setBusy(true);
    setActivity('Checking upload…');
    try {
      const current = await request<ImportView>(`/imports/${record.id}`);
      setRecord(current);
      if (current.phase !== 'staging') return;
      await uploadPackage(
        current,
        files,
        true,
        lifecycle.current.signal,
        setUploadProgress,
        setRecord,
      );
    } catch (error) {
      report(error);
    } finally {
      finish();
    }
  }
  async function editReview() {
    if (!record) return;
    setBusy(true);
    try {
      const currentItem = await request<Item>(`/items/${item.id}`);
      setItemRevision(currentItem.revision);
      const decision = record.review;
      setIdentity(
        decision?.identity.identity === 'candidate' ? decision.identity.key : 'unidentified',
      );
      setAttach(!!record.association.item_id);
      setSpecimen(record.association.specimen_id || '');
      setComponent(record.association.component_id || '');
      setCarrier(record.association.carrier_id || '');
      setEditingReview(true);
    } catch (error) {
      report(error);
    } finally {
      finish();
    }
  }
  useEffect(() => {
    if (record?.phase !== 'analyzing' || !record.analysis_job_id) return;
    const controller = new AbortController();
    const id = record.id;
    setJob(undefined);
    setAnalysisError('');
    void waitForJob(
      record.analysis_job_id,
      (value) => {
        if (!controller.signal.aborted) setJob(value);
      },
      controller.signal,
    )
      .then(async () => {
        const value = await api<ImportView>(`/imports/${id}`, { signal: controller.signal });
        if (!controller.signal.aborted) {
          setRecord(value);
          jobsChanged();
        }
      })
      .catch((error) => {
        if (!controller.signal.aborted)
          setAnalysisError(error instanceof Error ? error.message : String(error));
      });
    return () => controller.abort();
  }, [record?.id, record?.phase, record?.analysis_job_id, analysisPollRevision]);
  async function beginReview() {
    if (!record) return;
    setBusy(true);
    try {
      const accepted = await request<{ job_id: string }>(`/imports/${record.id}/analysis`, {
        method: 'POST',
        body: JSON.stringify({ module: item.domain.module }),
      });
      setRecord({ ...record, analysis_job_id: accepted.job_id });
      jobsChanged();
    } catch (error) {
      report(error);
    } finally {
      finish();
    }
  }
  function association(): Association {
    if (!attach) return { item_id: null, specimen_id: null, component_id: null, carrier_id: null };
    return {
      item_id: item.id,
      specimen_id: specimen || null,
      component_id: component || null,
      carrier_id: carrier || null,
    };
  }
  async function saveReview() {
    if (!record) return;
    setBusy(true);
    try {
      const choice =
        identity === 'unidentified'
          ? { identity: 'unidentified' }
          : { identity: 'candidate', key: identity };
      const reviewed = await request<ImportView>(`/imports/${record.id}/review`, {
        method: 'PUT',
        body: JSON.stringify({
          expected_revision: record.revision,
          identity: choice,
          association: association(),
          expected_item_revision: attach ? itemRevision : null,
        }),
      });
      setRecord(reviewed);
      setConflict('');
      setEditingReview(false);
    } catch (error) {
      if (isApiRequestError(error) && error.code === 'revision_conflict') {
        setConflict(
          'This import or entry changed elsewhere. Your choices are kept; check them and save again.',
        );
        try {
          const [current, currentItem] = await Promise.all([
            request<ImportView>(`/imports/${record.id}`),
            request<Item>(`/items/${item.id}`),
          ]);
          setRecord(current);
          setItemRevision(currentItem.revision);
        } catch (refreshError) {
          report(
            new Error(
              `${requestErrorMessage(error)} Refresh also failed: ${requestErrorMessage(refreshError)}`,
            ),
          );
        }
      } else report(error);
    } finally {
      finish();
    }
  }
  async function publish() {
    if (!record) return;
    setBusy(true);
    setActivity('Saving originals…');
    setJob(undefined);
    try {
      const accepted = await request<{ job_id: string }>(`/imports/${record.id}/publish`, {
        method: 'POST',
      });
      jobsChanged();
      await waitForJob(accepted.job_id, setJob, lifecycle.current.signal);
      jobsChanged();
      try {
        setRecord(await request<ImportView>(`/imports/${record.id}`));
        onPublished(await request<Item>(`/items/${item.id}`));
      } catch (error) {
        throw new Error(
          `Originals saved. Refresh failed: ${requestErrorMessage(error)} Reopen the entry to reload it.`,
        );
      }
    } catch (error) {
      report(error);
      try {
        setRecord(await request<ImportView>(`/imports/${record.id}`));
      } catch (refreshError) {
        report(
          new Error(
            `${requestErrorMessage(error)} Status refresh also failed: ${requestErrorMessage(refreshError)}`,
          ),
        );
      }
    } finally {
      finish();
    }
  }

  return (
    <section
      data-uploading={!!uploadProgress}
      data-unsaved={
        editingReview ||
        (record?.phase === 'awaiting_review' &&
          !record.review &&
          (identity !== 'unidentified' || !attach || !!specimen || !!component || !!carrier))
      }
      className="import-workspace"
      aria-labelledby="import-heading"
    >
      <div className="section-heading">
        <div>
          <h3 id="import-heading">Manual import</h3>
        </div>
      </div>
      {!record && <p role="status">Loading saved import…</p>}
      {uploadProgress ? (
        <UploadMeter value={uploadProgress} />
      ) : job && !terminal.has(job.state) ? (
        <WorkProgress
          label={presentationLabel(job.phase)}
          completed={job.total_units ? job.completed_units : undefined}
          total={job.total_units}
          detail="Processing continues when you close this window."
        />
      ) : (
        activity && <WorkProgress label={activity} />
      )}
      {record && (
        <div className="import-docket">
          <header>
            <div>
              <span className="docket-phase">
                {record.phase === 'awaiting_review' && record.review
                  ? 'Choices saved · ready to save originals'
                  : manualImportStep(
                      record.phase,
                      record.source.kind,
                      !!record.analysis_job_id && (!job || !terminal.has(job.state)),
                    )}
              </span>
              <strong className="docket-title">{record.source.package_name}</strong>
            </div>
            <span>Upload {percent(done, total)}%</span>
          </header>
          {record.phase === 'analyzing' && (
            <p className="notice">
              {record.analysis_job_id && (!job || !terminal.has(job.state))
                ? 'Analyzing files. You can close this panel and come back.'
                : 'Files uploaded but not attached yet. Choose Check import.'}
            </p>
          )}
          {record.phase === 'analyzing' && analysisError && (
            <p role="alert">
              {analysisError}{' '}
              <button onClick={() => setAnalysisPollRevision((value) => value + 1)}>
                Refresh analysis status
              </button>
            </p>
          )}
          {record.phase === 'awaiting_review' && !record.review && (
            <p className="notice">
              Analysis done. Save your choices below, then choose Save originals.
            </p>
          )}
          <progress
            max={Math.max(total, 1)}
            value={total ? done : 1}
            aria-label="Upload progress"
          />
          <p className="muted" role="status" aria-live="polite">
            {checkingFiles
              ? 'Checking selected files against the upload'
              : job
                ? `${presentationLabel(job.phase)}: ${percent(job.completed_units, job.total_units)}%`
                : `${done.toLocaleString()} of ${total.toLocaleString()} bytes uploaded`}
          </p>
          <h4>Files in this import</h4>
          <div className="package-files" role="list">
            {record.files.map((file) => (
              <div role="listitem" key={file.name}>
                <span>{file.name}</span>
                <small>
                  {file.received_bytes.toLocaleString()} / {file.bytes.toLocaleString()} bytes ·{' '}
                  {file.digest ? 'Checksum saved' : 'Checksum pending'}
                </small>
              </div>
            ))}
          </div>
          {record.limitations.length > 0 && (
            <div className="import-limitations">
              <h4>Analysis limitations</h4>
              <ul>
                {record.limitations.map((value) => (
                  <li key={value}>{value}</li>
                ))}
              </ul>
            </div>
          )}
          {!uploadProgress && record.phase === 'staging' && record.source.kind === 'browser' && (
            <form
              aria-label="Resume upload"
              onSubmit={(event) => {
                event.preventDefault();
                void resume();
              }}
            >
              <p className="notice">
                Upload interrupted? Select the same files to continue where it stopped.
              </p>
              <label>
                Original files
                <input
                  aria-label="Original files"
                  type="file"
                  disabled={busy}
                  multiple
                  onChange={(event) => setFiles(Array.from(event.target.files || []))}
                />
              </label>
              <button className="primary" disabled={busy || !files.length}>
                Resume upload
              </button>
            </form>
          )}
          {record.phase === 'analyzing' && (
            <button
              className="primary"
              disabled={busy || (!!record.analysis_job_id && (!job || !terminal.has(job.state)))}
              onClick={() => void beginReview()}
            >
              {record.analysis_job_id && (!job || !terminal.has(job.state))
                ? 'Analysis in progress…'
                : 'Check import'}
            </button>
          )}
          {conflict && (
            <p className="notice conflict" role="alert">
              {conflict}
            </p>
          )}
          {record.phase === 'awaiting_review' &&
            (!record.review || !!conflict || editingReview) && (
              <form
                aria-label="Check import"
                onSubmit={(event) => {
                  event.preventDefault();
                  void saveReview();
                }}
              >
                <fieldset>
                  <legend>Identity</legend>
                  <label>
                    <input
                      type="radio"
                      name="identity"
                      value="unidentified"
                      checked={identity === 'unidentified'}
                      onChange={(event) => setIdentity(event.target.value)}
                    />{' '}
                    Keep unidentified
                  </label>
                  {candidates.map((candidate) => (
                    <label key={candidate.key}>
                      <input
                        type="radio"
                        name="identity"
                        value={candidate.key}
                        checked={identity === candidate.key}
                        onChange={(event) => setIdentity(event.target.value)}
                      />{' '}
                      {candidate.label}
                    </label>
                  ))}
                </fieldset>
                <fieldset>
                  <legend>Attach to</legend>
                  <label>
                    <input
                      type="radio"
                      name="attachment"
                      checked={attach}
                      onChange={() => setAttach(true)}
                    />{' '}
                    Attach to {item.title}
                  </label>
                  <label>
                    <input
                      type="radio"
                      name="attachment"
                      checked={!attach}
                      onChange={() => setAttach(false)}
                    />{' '}
                    Leave unattached
                  </label>
                </fieldset>
                {attach && item.specimens.length > 0 && (
                  <div className="form-grid">
                    <label>
                      Physical copy
                      <select
                        aria-label="Physical copy"
                        value={specimen}
                        onChange={(event) => {
                          setSpecimen(event.target.value);
                          setComponent('');
                          setCarrier('');
                        }}
                      >
                        <option value="">Entry only</option>
                        {item.specimens.map((value) => (
                          <option key={value.id} value={value.id}>
                            {value.label}
                          </option>
                        ))}
                      </select>
                    </label>
                    {selectedSpecimen && (
                      <label>
                        Part
                        <select
                          aria-label="Part"
                          value={component}
                          onChange={(event) => {
                            setComponent(event.target.value);
                            setCarrier('');
                          }}
                        >
                          <option value="">Copy only</option>
                          {selectedSpecimen.components.map((value) => (
                            <option key={value.id} value={value.id}>
                              {value.position}. {value.label}
                            </option>
                          ))}
                        </select>
                      </label>
                    )}
                    {selectedComponent?.carrier && (
                      <label>
                        Carrier
                        <select
                          aria-label="Carrier"
                          value={carrier}
                          onChange={(event) => setCarrier(event.target.value)}
                        >
                          <option value="">Part only</option>
                          <option value={selectedComponent.carrier.id}>
                            {selectedComponent.carrier.label}
                          </option>
                        </select>
                      </label>
                    )}
                  </div>
                )}
                <button className="primary" disabled={busy}>
                  Save choices
                </button>
              </form>
            )}
          {record.phase === 'awaiting_review' && record.review && !conflict && !editingReview && (
            <div className="review-decision">
              <p>
                <strong>Choices saved.</strong>{' '}
                {record.review.identity.identity === 'unidentified'
                  ? 'Left unidentified.'
                  : 'Match selected.'}
              </p>
              <button disabled={busy} onClick={() => void editReview()}>
                Edit choices
              </button>
              <button className="primary" disabled={busy} onClick={() => void publish()}>
                Save originals
              </button>
            </div>
          )}
          {record.phase === 'published' && (
            <p className="notice" role="status">
              Originals saved.
            </p>
          )}
        </div>
      )}
    </section>
  );
}
