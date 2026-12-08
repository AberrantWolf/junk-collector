import React, {
  useEffect,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
  collectionType,
} from '@collector/runtime';
import type { components } from '../generated/api';
import ActionMenu from '../shared/action-menu';
import ProcessingWorkspace from './processing-workspace';
import CleanReimport from './clean-reimport';
import GuidedIngest from '../review/guided-ingest';
import ExtraFormats from './extra-formats';
import AccurateRipCheck from './accuraterip-check';
import { DeleteFilesDialog } from './remove-entry';
import { afterDeleting } from './deletion-notice';
import { presentationLabel } from '../shared/presentation-labels';
import { bytes } from '../shared/work-progress';
import { importTitles } from '../shared/import-origin';
import { AddFileToQueue, QueueNotice, RecordedChecks } from './entry-file-parts';
import type { CuratorSections, CuratorPartProps } from './curation-part';

// Curator parts for the Files tab, loaded from curation.js. Owned by chunk E4.
// Each import is listed with its original files, what is known about it
// (which album disc, the AccurateRip result) and its actions. Integrity
// hashes, structure checks and catalog checks stay apart under Expert
// checks; nothing here reads a file's bytes.

type S = components['schemas'];
type Item = S['PresentedItem'];
type Capture = S['PresentedCapture'];
type Work = S['WorkEntry'];

function originals(capture: Capture) {
  return capture.representations.filter((value) => value.role === 'preservation_master');
}

function ImportCard({
  item,
  capture,
  name,
  busy,
  setBusy,
  saved,
  fail,
  onSessionExpired,
  replacing,
  onUploading,
  onDeleted,
  onSplit,
}: CuratorPartProps & {
  capture: Capture;
  name: string;
  replacing: boolean;
  onUploading: (importId: string | undefined) => void;
  onDeleted: (message: string) => void;
  onSplit: (message: string, newItemId: string) => void;
}) {
  const [action, setAction] = useState<'retained' | 'upload' | 'split' | 'delete'>();
  const [preserveRelease, setPreserveRelease] = useState(false);
  const [splitting, setSplitting] = useState(false);
  const [queueNotice, setQueueNotice] = useState<{ error: boolean; text: string }>();
  const masters = originals(capture);
  const files = masters.flatMap((value) =>
    value.files.map((file) => ({ file, representation: value })),
  );
  const size = files.reduce((sum, { file }) => sum + file.bytes, 0);
  const { ImportNotes } = collectionType(item.domain.module).components;
  const checks = (item.accuraterip || []).filter((check) =>
    masters.some((master) => master.id === check.source_id),
  );
  const reload = async () => {
    try {
      saved(await api<Item>(`/items/${item.id}`));
    } catch (e) {
      fail(e);
    }
  };
  return (
    <article className="entry-import" aria-label={name}>
      <header>
        <div>
          <h4>{name}</h4>
          <small>
            {files.length === 1 ? '1 file' : `${files.length} files`} · {bytes(size)}
            {capture.purchase ? ' · purchase' : ''}
          </small>
        </div>
        {!item.deleted && (
          <ActionMenu label={`${name} actions`}>
            {masters.length > 0 && !replacing && (
              <button type="button" onClick={() => setAction('retained')}>
                Run this import again
              </button>
            )}
            {!replacing && (
              <button type="button" onClick={() => setAction('upload')}>
                Replace with new files
              </button>
            )}
            {item.domain.module === 'org.junk.music' && item.captures.length > 1 && (
              <button
                type="button"
                onClick={() => {
                  setPreserveRelease(false);
                  setAction('split');
                }}
              >
                Move to new entry…
              </button>
            )}
            <button type="button" onClick={() => setAction('delete')}>
              Delete these files…
            </button>
          </ActionMenu>
        )}
      </header>
      {ImportNotes && <ImportNotes item={item} capture={capture} />}
      {checks.map((check) => (
        <AccurateRipCheck
          key={check.source_id}
          itemId={item.id}
          sourceId={check.source_id}
          status={check.status}
          onComplete={() => void reload()}
        />
      ))}
      {files.length > 0 ? (
        <details className="entry-import-files">
          <summary>
            {files.length === 1 ? 'Original file' : `${files.length} original files`}
          </summary>
          <ul>
            {files.map(({ file, representation }) => (
              <li key={`${representation.id}/${file.index}`}>
                {item.deleted ? (
                  <span>{file.name}</span>
                ) : (
                  <a
                    href={`/api/v1/items/${item.id}/representations/${representation.id}/${file.index}`}
                    download={file.name}
                  >
                    {file.name}
                  </a>
                )}
                <small>{bytes(file.bytes)}</small>
                <AddFileToQueue
                  item={item}
                  representation={representation}
                  file={file}
                  onResult={setQueueNotice}
                />
              </li>
            ))}
          </ul>
          <QueueNotice message={queueNotice} />
        </details>
      ) : (
        <p className="muted">No original files are saved for this import.</p>
      )}
      {(action === 'retained' || action === 'upload') && (
        <CleanReimport
          key={action}
          item={item}
          capture={capture.id}
          source={action}
          busy={busy}
          setBusy={setBusy}
          onPublished={(next) => saved(next)}
          onUploading={onUploading}
          onError={fail}
          onClose={() => setAction(undefined)}
        />
      )}
      {action === 'split' && (
        <div className="notice" role="region" aria-label="Move import to a new entry">
          <p>Move {name} to its own separate entry.</p>
          <label>
            <input
              type="checkbox"
              checked={preserveRelease}
              disabled={splitting}
              onChange={(event) => setPreserveRelease(event.target.checked)}
            />{' '}
            Keep this entry’s release and details (split into a copy of the same release)
          </label>
          <p className="muted">
            {preserveRelease
              ? 'The new entry will inherit this entry’s chosen release and details.'
              : 'The new entry will start fresh without this entry’s release so it can be matched on its own.'}
          </p>
          <div className="inline-actions">
            <button
              type="button"
              className="primary"
              disabled={splitting || busy}
              onClick={async () => {
                setSplitting(true);
                setBusy(true);
                try {
                  const res = await api<S['SplitItemCapturesResult']>(
                    `/items/${item.id}/split-captures`,
                    {
                      method: 'POST',
                      body: JSON.stringify({
                        expected_revision: item.revision,
                        capture_ids: [capture.id],
                        preserve_release: preserveRelease,
                      }),
                    },
                  );
                  setAction(undefined);
                  onSplit(`Moved ${name} to a new entry.`, res.new_item_id);
                  await reload();
                } catch (e) {
                  fail(e);
                } finally {
                  setSplitting(false);
                  setBusy(false);
                }
              }}
            >
              {splitting ? 'Moving…' : 'Move to new entry'}
            </button>
            <button type="button" disabled={splitting} onClick={() => setAction(undefined)}>
              Cancel
            </button>
          </div>
        </div>
      )}
      {action === 'delete' && (
        <DeleteFilesDialog
          item={item}
          captureId={capture.id}
          title={`the files ${name.replace(/^Imported/, 'imported')}`}
          onClose={() => setAction(undefined)}
          onSessionExpired={onSessionExpired}
          onDone={(result: { freed: number; later: boolean }) => {
            setAction(undefined);
            onDeleted(
              `Deleted the files ${name.replace(/^Imported/, 'imported')} (${files.length === 1 ? '1 file' : `${files.length} files`})${afterDeleting(result)}`,
            );
            void reload();
          }}
        />
      )}
    </article>
  );
}

// The imports this person started for the entry, newest first, including
// ones cleared from Activity. The server filters by kind, so other work on
// the entry (checks, extra formats) never crowds imports off the page. Each
// opens in Activity, where its whole story is.
const historyPage = (item: string, cursor?: string) =>
  `/work?item_id=${encodeURIComponent(item)}&kind=import&include_archived=true&limit=25${cursor ? `&cursor=${encodeURIComponent(cursor)}` : ''}`;
// One import's steps, errors, server folder clean-up and where its files
// went, read only once opened. Imports Add made show here; others (an
// upload not started from Add) are finished on their page in Activity.
function ImportDetails({
  entry,
  item,
  busy,
  setBusy,
  saved,
  fail,
}: CuratorPartProps & { entry: Work }) {
  const [open, setOpen] = useState(false);
  if (!entry.guided) return null;
  return (
    <details
      className="entry-import-details"
      open={open}
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary>Import details</summary>
      {open && (
        <GuidedIngest
          initialImportId={entry.target.id}
          collectionId={entry.collection_id || item.collection_id}
          busy={busy}
          setBusy={setBusy}
          onPublished={(next) => {
            if (next.id === item.id) saved(next);
          }}
          onError={fail}
        />
      )}
    </details>
  );
}
function ImportHistory(props: CuratorPartProps) {
  const { item, open, onSessionExpired } = props;
  const [entries, setEntries] = useState<Work[]>();
  const [next, setNext] = useState<string | null>(null);
  const [more, setMore] = useState(false);
  const [error, setError] = useState('');
  const [retry, setRetry] = useState(0);
  const failed = (e: unknown) => {
    if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
    else setError(requestErrorMessage(e));
  };
  useEffect(() => {
    const controller = new AbortController();
    setError('');
    api<S['Page_WorkEntry']>(historyPage(item.id), {
      signal: controller.signal,
      operation: 'Read import history',
    })
      .then((page) => {
        if (controller.signal.aborted) return;
        setEntries(page.items);
        setNext(page.next_cursor ?? null);
      })
      .catch((e) => {
        if (!controller.signal.aborted) failed(e);
      });
    return () => controller.abort();
  }, [item.id, item.revision, retry]);
  async function showMore() {
    if (!next) return;
    setMore(true);
    setError('');
    try {
      const page = await api<S['Page_WorkEntry']>(historyPage(item.id, next), {
        operation: 'Read import history',
      });
      setEntries((current) => [
        ...(current || []),
        ...page.items.filter(
          (entry) => !current?.some((seen) => seen.target.id === entry.target.id),
        ),
      ]);
      setNext(page.next_cursor ?? null);
    } catch (e) {
      failed(e);
    } finally {
      setMore(false);
    }
  }
  if (error && !entries)
    return (
      <p role="alert" className="notice error">
        Import history could not be loaded. {error}{' '}
        <button type="button" onClick={() => setRetry((v) => v + 1)}>
          Retry
        </button>
      </p>
    );
  if (!entries) return <p role="status">Loading import history…</p>;
  return (
    <>
      {entries.length ? (
        <ul className="entry-import-history">
          {entries.map((entry) => (
            <li key={entry.target.id}>
              <span>
                <strong>{entry.name}</strong>
                <small>
                  {presentationLabel(entry.status)} ·{' '}
                  {new Date(entry.created_at * 1000).toLocaleString()}
                  {entry.archived ? ' · cleared from Activity' : ''}
                </small>
              </span>
              <a
                href={`/activity?work=${encodeURIComponent(`${entry.target.kind}:${entry.target.id}`)}`}
              >
                Open in Activity
              </a>
              <ImportDetails {...props} entry={entry} />
            </li>
          ))}
        </ul>
      ) : (
        <p className="muted">
          You haven’t started any imports for this entry. Imports other people started are listed
          with the entry’s files.
        </p>
      )}
      {next && (
        <p>
          <button type="button" disabled={more} onClick={() => void showMore()}>
            Show older imports
          </button>
        </p>
      )}
      {error && (
        <p role="alert" className="notice error">
          {error}
        </p>
      )}
      <p className="muted">
        Shows the imports you started, including ones cleared from Activity.{' '}
        <button type="button" onClick={() => open('collector-open-work')}>
          All activity
        </button>
      </p>
    </>
  );
}

// One view of a replacement at a time. While a card uploads the new files
// it shows that upload, and the "Replacement in progress" panel stays hidden
// so it cannot offer to resume an upload that is still running. Once the
// upload ends, the panel follows the import (and offers resume only if the
// upload stopped short). No new replacement can start while one uploads.
function Imports(props: CuratorPartProps) {
  const { item, busy, setBusy, saved, fail, open } = props;
  const [uploading, setUploading] = useState<string>();
  // Said here, not on the import's card: deleting its files removes the card.
  // Named by date, source and size, since the card is gone afterwards.
  const [deleted, setDeleted] = useState('');
  const [splitNotice, setSplitNotice] = useState<{ text: string; newItemId: string }>();
  const panel =
    item.reimport_import_id && item.reimport_import_id !== uploading
      ? item.reimport_import_id
      : undefined;
  const replacing = !!uploading;
  const titles = importTitles(item.captures);
  return (
    <>
      {panel && (
        <section className="entry-replacement" aria-label="Replacement in progress">
          <h4>Replacement in progress</h4>
          <GuidedIngest
            key={panel}
            initialImportId={panel}
            collectionId={item.collection_id}
            busy={busy}
            setBusy={setBusy}
            onPublished={(next) => saved(next)}
            onError={fail}
          />
        </section>
      )}
      {deleted && (
        <p role="status" className="notice">
          {deleted}
        </p>
      )}
      {splitNotice && (
        <p role="status" className="notice">
          {splitNotice.text}{' '}
          <a
            href={`/entry/${encodeURIComponent(splitNotice.newItemId)}?collection=${encodeURIComponent(item.collection_id)}`}
          >
            Open new entry
          </a>
        </p>
      )}
      {item.captures.length ? (
        item.captures.map((capture) => (
          <ImportCard
            key={capture.id}
            {...props}
            capture={capture}
            name={titles.get(capture.id)!}
            replacing={replacing}
            onUploading={setUploading}
            onDeleted={setDeleted}
            onSplit={(text, newItemId) => setSplitNotice({ text, newItemId })}
          />
        ))
      ) : (
        <p className="muted">No files are imported for this entry yet.</p>
      )}
      {!item.deleted && (
        <p className="entry-add-files">
          <button
            type="button"
            onClick={() =>
              open('collector-open-imports', { collection: item.collection_id, attach: item.id })
            }
          >
            Add files
          </button>{' '}
          <small className="muted">
            Opens Add with this entry chosen; it checks the files before importing them.
          </small>
        </p>
      )}
    </>
  );
}

export const filesSections: CuratorSections = {
  imports: (props) => <Imports {...props} />,
  'extra-formats': ({ item, saved, onSessionExpired }) => (
    <ExtraFormats
      key={item.id}
      item={item}
      onChanged={(next) => saved(next)}
      onSessionExpired={onSessionExpired}
    />
  ),
  history: (props) => <ImportHistory {...props} />,
  expert: ({ item, busy, setBusy, saved, fail, onSessionExpired }) => (
    <>
      <RecordedChecks item={item} onSessionExpired={onSessionExpired} />
      <ProcessingWorkspace
        item={item}
        busy={busy}
        setBusy={setBusy}
        onError={fail}
        onChanged={(next) => saved(next)}
      />
    </>
  ),
};
