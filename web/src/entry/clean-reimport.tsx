import React, {
  useEffect,
  useRef,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
  collectionType,
} from '@collector/runtime';
import type { components } from '../generated/api';
import { uploadPackage, type UploadProgress } from '../imports/package-upload';
import { UploadMeter } from '../shared/work-progress';
type Item = components['schemas']['PresentedItem'];
type Plan = components['schemas']['IngestPlan'];
type Options = components['schemas']['CleanReimportOptions'];
// "Run this import again" (source "retained": the saved originals, no
// upload) or "Replace with new files" (source "upload") for one import on
// the Files tab. Both show what will change before anything starts. The
// current files stay saved and playable until the replacement is stored;
// the server swaps them only then.
// This card shows the replacement only while it uploads the new files. Once
// the upload ends (or there is none), it hands the refreshed entry over and
// the Files tab's "Replacement in progress" panel follows the import from
// there; `onUploading` tells the tab which import is uploading so that panel
// stays hidden, and offers no resume, until the upload has really stopped.
export default function CleanReimport({
  item,
  capture,
  source,
  busy,
  setBusy,
  onPublished,
  onUploading,
  onError,
  onClose,
}: {
  item: Item;
  capture: string;
  source: 'retained' | 'upload';
  busy: boolean;
  setBusy: (value: boolean) => void;
  onPublished: (item: Item) => void;
  onUploading: (importId: string | undefined) => void;
  onError: (error: unknown) => void;
  onClose: () => void;
}) {
  const [files, setFiles] = useState<File[]>([]);
  const [resetMetadata, setResetMetadata] = useState(false);
  const [resetArtwork, setResetArtwork] = useState(false);
  const [automatic, setAutomatic] = useState(true);
  const [review, setReview] = useState<{
    plan: Plan;
    options: Options;
    revision: number;
    files: File[];
    key: string;
    automatic: boolean;
  }>();
  const [error, setError] = useState('');
  const [importId, setImportId] = useState('');
  const [progress, setProgress] = useState<UploadProgress>();
  const lifecycle = useRef(new AbortController());
  useEffect(() => {
    lifecycle.current = new AbortController();
    return () => lifecycle.current.abort();
  }, []);
  const original = item.captures
    .find((value) => value.id === capture)
    ?.representations.find((value) => value.role === 'preservation_master');
  async function preview() {
    setBusy(true);
    setError('');
    try {
      if (source === 'retained' && !original)
        throw new Error('This import has no saved original files. Upload a replacement.');
      if (source === 'upload' && !files.length) throw new Error('Choose the replacement files.');
      const signal = lifecycle.current.signal;
      const metadata = await api<components['schemas']['MetadataReviewView']>(
        `/items/${item.id}/metadata`,
        { signal },
      );
      const plan = await api<Plan>('/ingests/plan', {
        method: 'POST',
        signal,
        body: JSON.stringify({
          collection_id: item.collection_id,
          packages: [
            {
              source: {
                kind: 'browser',
                label: null,
                package_name: source === 'retained' ? 'Retained original' : files[0].name,
              },
              files:
                source === 'retained'
                  ? original!.files.map((file) => ({
                      name: file.name,
                      bytes: file.bytes,
                      sha256: file.digest.hex,
                    }))
                  : files.map((file) => ({
                      name: file.webkitRelativePath || file.name,
                      bytes: file.size,
                      sha256: null,
                    })),
              anchor_file_index: null,
            },
          ],
        }),
      });
      const canAnalyze = plan.packages.every((pkg) => pkg.analysis_available);
      if (!canAnalyze) setAutomatic(false);
      setReview({
        plan,
        options: {
          replace_captures: [capture],
          retained_representation: source === 'retained' ? original!.id : null,
          reset_metadata: resetMetadata,
          reset_artwork: resetArtwork,
          expected_metadata_revision: metadata.revision,
        },
        revision: item.revision,
        files: [...files],
        key: crypto.randomUUID(),
        automatic: automatic && canAnalyze,
      });
    } catch (error) {
      setError(requestErrorMessage(error));
      onError(error);
    } finally {
      setBusy(false);
    }
  }
  async function start() {
    if (!review) return;
    setBusy(true);
    setError('');
    const signal = lifecycle.current.signal;
    let id = '';
    let stopped = false;
    try {
      const accepted = await api<components['schemas']['AcceptedIngest']>('/ingests', {
        method: 'POST',
        signal,
        headers: { 'Idempotency-Key': review.key },
        body: JSON.stringify({
          plan: review.plan,
          destination: { item_id: item.id, expected_revision: review.revision },
          clean_reimport: review.options,
          analysis: review.automatic ? 'automatic' : 'preserve_only',
          enrichment: review.automatic ? 'automatic' : 'none',
          prepare_music: false,
        }),
      });
      id = accepted.imports[0]?.import_id || '';
      if (!id) throw new Error('No reimport was accepted.');
      setImportId(id);
      onUploading(id);
      const detail = await api<components['schemas']['IngestDetail']>(`/ingests/${id}`, { signal });
      if (!review.options.retained_representation && detail.import.phase === 'staging')
        await uploadPackage(detail.import, review.files, false, signal, setProgress, () => {});
    } catch (error) {
      stopped = true;
      if (!signal.aborted) {
        setError(
          requestErrorMessage(error) +
            (id ? ' The upload stopped; resume it under “Replacement in progress” above.' : ''),
        );
        if (isApiRequestError(error) && error.code === 'unauthenticated') onError(error);
      }
    }
    // The upload has finished or stopped: from here the tab's single
    // "Replacement in progress" panel shows the import, with a resume form
    // only when the upload stopped short.
    setProgress(undefined);
    if (id) onUploading(undefined);
    if (signal.aborted) {
      setBusy(false);
      return;
    }
    try {
      if (id) onPublished(await api<Item>(`/items/${item.id}`, { signal }));
    } catch (error) {
      if (!signal.aborted) onError(error);
    }
    setBusy(false);
    if (id && !stopped) onClose();
  }
  const title = source === 'retained' ? 'Run this import again' : 'Replace with new files';
  return (
    <section
      className="guided-ingest"
      aria-label={title}
      data-unsaved={!importId && (!!review || !!files.length)}
      data-uploading={!!progress}
    >
      <h4>{title}</h4>
      <p>
        {source === 'retained'
          ? 'Reads the saved original files again and redoes the checks and lookups, with no upload.'
          : 'Uploads new original files in place of these.'}{' '}
        To fix the {collectionType(item.domain.module).nouns.entry.one}’s name, use the Identity tab
        instead
        {item.supports_listening
          ? '; to fix a track’s name, use Edit tracks on the Overview tab'
          : ''}
        . The current files stay saved and playable until the replacement is stored.
      </p>
      {importId ? (
        <>
          {progress ? (
            <UploadMeter value={progress} />
          ) : busy ? (
            <p role="status">Starting the replacement…</p>
          ) : null}
          {!busy && (
            <button type="button" onClick={onClose}>
              Close
            </button>
          )}
        </>
      ) : (
        <>
          <fieldset disabled={busy || !!review}>
            <legend>Options</legend>
            {source === 'upload' && (
              <label>
                Replacement files
                <input
                  type="file"
                  multiple
                  onChange={(event) => setFiles(Array.from(event.target.files || []))}
                />
              </label>
            )}
            <label>
              <input
                type="checkbox"
                checked={automatic}
                onChange={(event) => setAutomatic(event.target.checked)}
              />
              Analyze and look up the name automatically
            </label>
            <label>
              <input
                type="checkbox"
                checked={resetMetadata}
                onChange={(event) => setResetMetadata(event.target.checked)}
              />
              Clear the name and details I typed
            </label>
            <label>
              <input
                type="checkbox"
                checked={resetArtwork}
                onChange={(event) => setResetArtwork(event.target.checked)}
              />
              Clear my cover choice
            </label>
          </fieldset>
          {!review ? (
            <span className="button-row">
              <button type="button" disabled={busy} onClick={() => void preview()}>
                Check what will change
              </button>
              <button type="button" disabled={busy} onClick={onClose}>
                Cancel
              </button>
            </span>
          ) : (
            <section aria-label="What will change">
              <h4>What will change</h4>
              <ul>
                <li>Unfinished work for this import stops.</li>
                <li>Automatic names and details start fresh.</li>
                <li>
                  {review.options.reset_metadata
                    ? 'The name and details you typed will be cleared.'
                    : 'The name and details you typed will be kept.'}
                </li>
                <li>
                  {review.options.reset_artwork
                    ? 'Your cover choice will be cleared.'
                    : 'Your cover choice will be kept.'}
                </li>
              </ul>
              <p>
                {review.options.retained_representation
                  ? 'The saved files are checked against their checksums first.'
                  : 'The replacement files will be uploaded.'}
              </p>
              {review.plan.packages
                .flatMap((pkg) => pkg.blockers)
                .map((blocker, index) => (
                  <p key={index}>{blocker.message}</p>
                ))}
              <span className="button-row">
                <button
                  type="button"
                  className="primary"
                  disabled={busy}
                  onClick={() => void start()}
                >
                  {source === 'retained' ? 'Run it again' : 'Start replacement'}
                </button>
                <button type="button" disabled={busy} onClick={() => setReview(undefined)}>
                  Back to options
                </button>
              </span>
            </section>
          )}
        </>
      )}
      {error && <p role="alert">{error}</p>}
    </section>
  );
}
