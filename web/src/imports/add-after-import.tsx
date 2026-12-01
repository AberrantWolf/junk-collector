import MoreButton from '../shared/more-button';
import ImportAlbumEditor, { type AlbumTarget } from './import-album-editor';
import { presentationLabel } from '../shared/presentation-labels';
import React, {
  useEffect,
  useRef,
  useState,
  api,
  requestErrorMessage,
  isApiRequestError,
} from '@collector/runtime';
import { loadDraft, saveDraft, listDrafts } from './intake-drafts';
import { UploadMeter, bytes } from '../shared/work-progress';
import { type S, type Session, type Member } from './add-model';
import type { ImportsState } from './library-imports';
import { transfers, originalFiles, transferBatch, uploadLabel } from './add-upload';
import {
  finishedLine,
  flacOutcome,
  someNames,
  cleanupQuestion,
  cleanupButton,
  settleReceipt,
  receiptPrefix,
  receiptKey,
  type WaitingReceipt,
  type ReceiptOutcome,
  type Request,
} from './add-after-import-model';

// Add page after Start: the import's progress and upload, then what it came
// to (with a link to each group in Review), the inbox cleanup offer and the
// receipt it records; also the list of imports still running. Owned by chunk A4.
type IntakePage<T> = { items: T[]; next_cursor: string | null };
// Only batches still saving or running are listed here; finished work and its
// results are in Review.
export function SavedImports({
  collection,
  onOpen,
  onReview,
  onSessionExpired,
}: {
  collection: string;
  onOpen: (session: Session) => void;
  onReview: () => void;
  onSessionExpired: () => void;
}) {
  const [page, setPage] = useState<IntakePage<Session>>();
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const request = useRef<AbortController | null>(null);
  // How many imports the first page held, to tell whether more were loaded.
  const firstPage = useRef(0);

  async function load(cursor?: string) {
    if (request.current) return;
    const controller = new AbortController();
    request.current = controller;
    const { signal } = controller;
    const params = new URLSearchParams({ limit: '50' });
    if (collection) params.set('collection_id', collection);
    if (cursor) params.set('cursor', cursor);
    setLoading(true);
    setError('');
    try {
      const next = await api<IntakePage<Session>>(`/intakes?${params}`, { signal });
      if (!cursor) firstPage.current = next.items.length;
      setPage((previous) => ({
        items: cursor ? [...(previous?.items || []), ...next.items] : next.items,
        next_cursor: next.next_cursor,
      }));
    } catch (error) {
      if (signal.aborted) return;
      if (isApiRequestError(error) && error.code === 'unauthenticated') onSessionExpired();
      else setError(requestErrorMessage(error));
    } finally {
      if (request.current === controller) request.current = null;
      if (!signal.aborted) setLoading(false);
    }
  }
  useEffect(() => {
    void load();
    return () => {
      request.current?.abort();
      request.current = null;
    };
  }, []);
  const unfinished = page?.items.filter(
    (session) => !['completed', 'cancelled'].includes(session.state),
  );
  // An import listed here finishes on its own, so read the list again while
  // any is still running; otherwise a finished import stays listed. Only the
  // first page is read again, so this waits while older pages are shown.
  const running =
    !!unfinished?.length && !loading && !error && page?.items.length === firstPage.current;
  useEffect(() => {
    if (!running) return;
    const timer = setTimeout(() => void load(), 3000);
    return () => clearTimeout(timer);
  }, [page, running]);
  return (
    <section aria-label="Unfinished imports">
      <h2>Unfinished imports</h2>
      {page && !unfinished?.length && (
        <p className="muted">
          {page.next_cursor
            ? 'None of the newest imports are still running; older ones may be.'
            : 'No imports are still running.'}{' '}
          <button onClick={onReview}>See finished imports in Review</button>
        </p>
      )}
      <div className="striped-imports" aria-busy={loading}>
        {unfinished?.map((session) => (
          <button className="collection-row" key={session.id} onClick={() => onOpen(session)}>
            <span className="row-text">
              <strong>
                {new Date(session.created_at).toLocaleString()} · {session.package_count}{' '}
                {session.package_count === 1 ? 'folder' : 'folders'}
              </strong>
              <small>
                {presentationLabel(session.state)} · {session.preserved} originals saved ·{' '}
                {session.needs_attention} need you
              </small>
            </span>
          </button>
        ))}
      </div>
      {error && (
        <p role="alert" className="notice error">
          {error} {!page && <button onClick={() => void load()}>Retry loading imports</button>}
        </p>
      )}
      {!page && loading && <p role="status">Loading saved imports…</p>}
      {page?.next_cursor && (
        <MoreButton
          loading={loading}
          loadingText="Loading imports…"
          onClick={() => void load(page.next_cursor!)}
        >
          More imports
        </MoreButton>
      )}
    </section>
  );
}

function albumTarget(member: Member): AlbumTarget | undefined {
  const item = member.import;
  if (
    member.plan.music_actions_available &&
    item?.capture_revision != null &&
    item.target_item_id
  ) {
    return { id: item.target_item_id, title: member.plan.default_title };
  }
}

function ImportedMembers({
  id,
  members,
  cursor,
  loading,
  busy,
  onMore,
  onChanged,
  onSessionExpired,
  children,
}: {
  id: string;
  members: Member[];
  cursor: string | null;
  loading: boolean;
  busy: boolean;
  onMore: () => void;
  onChanged: () => void;
  onSessionExpired: () => void;
  children: (member: Member) => React.ReactNode;
}) {
  const [selection, setSelection] = useState(new Set<string>());
  const [all, setAll] = useState(false);
  const [editor, setEditor] = useState<AlbumTarget[]>();
  const [preparing, setPreparing] = useState(false);
  const [error, setError] = useState('');
  const selectAll = useRef<HTMLInputElement>(null);
  const editButton = useRef<HTMLButtonElement>(null);
  const request = useRef<AbortController | null>(null);
  useEffect(() => () => request.current?.abort(), []);
  const selected = (id: string) => all !== selection.has(id);
  const selectable = members.some((member) => albumTarget(member));
  const hasSelection = members.some((member) => {
    const album = albumTarget(member);
    return album && selected(album.id);
  });
  const locked = busy || preparing || !!editor;
  useEffect(() => {
    if (selectAll.current) selectAll.current.indeterminate = selection.size > 0;
  }, [selection, selectable]);

  async function openEditor() {
    if (request.current) return;
    const controller = new AbortController();
    request.current = controller;
    const { signal } = controller;
    const albums = new Map<string, AlbumTarget>();
    const add = (rows: Member[]) => {
      for (const member of rows) {
        const album = albumTarget(member);
        if (album && selected(album.id) && !albums.has(album.id)) albums.set(album.id, album);
      }
    };
    setPreparing(true);
    setError('');
    try {
      add(members);
      let next = all ? cursor : null;
      while (next) {
        const page: IntakePage<Member> = await api(
          `/intakes/${id}/members?limit=32&cursor=${next}`,
          { signal },
        );
        add(page.items);
        next = page.next_cursor;
      }
      if (albums.size) setEditor([...albums.values()]);
      else setError('No albums selected.');
    } catch (error) {
      if (signal.aborted) return;
      if (isApiRequestError(error) && error.code === 'unauthenticated') onSessionExpired();
      else setError(requestErrorMessage(error));
    } finally {
      request.current = null;
      if (!signal.aborted) setPreparing(false);
    }
  }

  return (
    <>
      {selectable && (
        <div className="intake-selection">
          <label className="intake-select">
            <input
              ref={selectAll}
              type="checkbox"
              checked={all && !selection.size}
              disabled={locked}
              onChange={() => {
                setAll(!all || selection.size > 0);
                setSelection(new Set());
              }}
            />{' '}
            Select all imported albums
          </label>
          <button
            ref={editButton}
            disabled={locked || (!hasSelection && !(all && cursor))}
            onClick={() => void openEditor()}
          >
            Edit selected
          </button>
          {preparing && <span role="status">Finding selected albums…</span>}
        </div>
      )}
      {error && (
        <p role="alert" className="notice error">
          {error}
        </p>
      )}
      <div className="intake-members striped-imports" aria-busy={loading}>
        {members.map((member) => {
          const album = albumTarget(member);
          return (
            <div className="care-row" key={member.position}>
              {album && (
                <label className="intake-select">
                  <input
                    type="checkbox"
                    aria-label={`Select ${album.title}`}
                    checked={selected(album.id)}
                    disabled={locked}
                    onChange={(event) => {
                      const checked = event.target.checked;
                      setSelection((current) => {
                        const next = new Set(current);
                        if (checked !== all) next.add(album.id);
                        else next.delete(album.id);
                        return next;
                      });
                    }}
                  />
                </label>
              )}
              {children(member)}
            </div>
          );
        })}
      </div>
      {cursor && (
        <MoreButton
          loading={loading}
          loadingText="Loading folders…"
          disabled={locked}
          onClick={onMore}
        >
          More folders
        </MoreButton>
      )}
      {editor && (
        <ImportAlbumEditor
          albums={editor}
          onClose={() => {
            setEditor(undefined);
            requestAnimationFrame(() => editButton.current?.focus());
          }}
          onChanged={onChanged}
          onSessionExpired={onSessionExpired}
        />
      )}
    </>
  );
}

// Polls what the batch came to until nothing of it is still working.
function useBatchSummary(intake: string, state: Session['state'] | undefined, tick: number) {
  const [summary, setSummary] = useState<S['IntakeReviewSummary']>();
  const finished = summary?.intake_id === intake && summary.finished;
  useEffect(() => {
    if (!intake || !state || state === 'draft' || finished) return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    const poll = async () => {
      try {
        const next = await api<S['IntakeReviewSummary']>(`/intakes/${intake}/review-summary`, {
          signal: controller.signal,
        });
        if (controller.signal.aborted) return;
        setSummary(next);
        if (next.finished) return;
      } catch {
        // The page's own poll reports errors; this one tries again.
        if (controller.signal.aborted) return;
      }
      timer = setTimeout(() => void poll(), 3000);
    };
    void poll();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [intake, state, finished, tick]);
  return summary?.intake_id === intake ? summary : undefined;
}

// Every folder of a finished batch, read once, for what the summary names.
function useAllMembers(intake: string, ready: boolean) {
  const [all, setAll] = useState<{ intake: string; members: Member[] }>();
  useEffect(() => {
    if (!ready) return;
    const controller = new AbortController();
    void (async () => {
      const found: Member[] = [];
      let cursor: string | null = null;
      do {
        const page: IntakePage<Member> = await api(
          `/intakes/${intake}/members?limit=32${cursor ? '&cursor=' + encodeURIComponent(cursor) : ''}`,
          { signal: controller.signal },
        );
        found.push(...page.items);
        cursor = page.next_cursor;
      } while (cursor);
      if (!controller.signal.aborted) setAll({ intake, members: found });
    })().catch(() => {
      /* The page's own poll reports errors. */
    });
    return () => controller.abort();
  }, [intake, ready]);
  return all?.intake === intake ? all.members : undefined;
}

export function AfterImport({ state }: { state: ImportsState }) {
  const {
    userId,
    collection,
    itemId,
    onQuery,
    onReview,
    onChanged,
    onSessionExpired,
    session,
    setSession,
    admissionJob,
    members,
    cursor,
    setError,
    busy,
    tick,
    setTick,
    pending,
    start,
    mutate,
    transfer,
    problems,
    loadingMembers,
    setLoadingMembers,
    loadedPages,
    setPageCount,
    memberRow,
    importMissing,
  } = state;
  const summary = useBatchSummary(itemId, session?.id === itemId ? session.state : undefined, tick);
  const finished = !!summary?.finished;
  const all = useAllMembers(itemId, finished);
  // Until the import has been read: the way back, and a line saying why the
  // page is empty. An import that can't be found says so.
  if (!session || session.id !== itemId)
    return (
      <div className="after-import">
        <div className="after-import-actions">
          <button onClick={() => onQuery({ item: '' })}>Back to Add</button>
        </div>
        {importMissing ? (
          <p className="notice">
            This import isn’t there any more. It may have been discarded, or it belongs to someone
            else.
          </p>
        ) : (
          <p role="status" className="muted">
            Loading the import…
          </p>
        )}
      </div>
    );
  const key = userId + ':' + session.id;
  const running = !['completed', 'cancelled', 'cancelling'].includes(session.state);
  const uploading = !!transfer?.running;
  // An upload that stopped, or never began in this tab, and can be picked up
  // again by choosing the same files.
  const resumable =
    !uploading &&
    running &&
    members.some(
      (m) =>
        m.plan.source.kind === 'browser' &&
        ((!m.import_id && !m.error) || m.import?.permissions.can_resume_upload),
    );
  const resume = (files: File[]) => {
    if (!files.length) return;
    originalFiles.set(key, files);
    void transferBatch(
      userId,
      session.id,
      files,
      uploadLabel(members.map((m) => m.plan.source.package_name)),
    );
    setTick((v) => v + 1);
  };
  const folders = session.expected_packages;
  return (
    <div className="after-import">
      <div className="after-import-actions">
        <button onClick={() => onQuery({ item: '' })}>Back to Add</button>
        {!finished && session.state !== 'draft' && (
          <button className="primary" onClick={() => onReview({ tab: 'progress', intake: itemId })}>
            Follow this import in Review
          </button>
        )}
      </div>
      <h2>
        {summary && finished
          ? finishedLine(summary)
          : `Importing ${folders} ${folders === 1 ? 'folder' : 'folders'}`}
      </h2>
      {!finished && (
        <p>
          {presentationLabel(session.state)} ·{' '}
          {session.package_count < folders
            ? `${session.package_count} of ${folders} folders listed · `
            : ''}
          {session.preserved} originals saved · {session.admitted} started ·{' '}
          {session.needs_attention} need you
        </p>
      )}
      {session.state === 'draft' && (
        <>
          <p>
            This import is saved but not started.{' '}
            {session.package_count < folders
              ? 'Its list of folders is still saving: resume saving first.'
              : 'Start it when you are ready.'}
          </p>
          {pending?.id === session.id && (
            <button disabled={busy} onClick={() => void start()}>
              Resume saving and start import
            </button>
          )}
          <button
            disabled={
              busy ||
              !session.package_count ||
              session.package_count !== folders ||
              session.file_count !== session.expected_files
            }
            onClick={() =>
              void mutate(async () => {
                setSession(
                  await api<Session>(`/intakes/${session.id}/start`, {
                    method: 'POST',
                    body: JSON.stringify({ expected_revision: session.revision }),
                  }),
                );
                setTick((v) => v + 1);
              }, 'Starting the import…')
            }
          >
            Start saved import
          </button>
        </>
      )}
      {running && !finished && (
        <button
          disabled={busy}
          onClick={() =>
            void mutate(async () => {
              setSession(await api<Session>(`/intakes/${session.id}/cancel`, { method: 'POST' }));
              transfers.get(key)?.controller.abort();
            }, 'Cancelling…')
          }
        >
          Cancel remaining work
        </button>
      )}
      {admissionJob?.state === 'failed' && (
        <p role="alert" className="notice error">
          Some folders could not start: {admissionJob.error}. Folders already started keep their
          saved originals.{' '}
          {admissionJob.retryable && (
            <button
              disabled={busy}
              onClick={() =>
                void mutate(async () => {
                  await api(`/jobs/${admissionJob.id}/retry`, { method: 'POST' });
                  setTick((v) => v + 1);
                }, 'Starting the remaining folders…')
              }
            >
              Retry remaining imports
            </button>
          )}
        </p>
      )}
      {transfer?.progress && <UploadMeter value={transfer.progress} />}
      {uploading && (
        <p className="notice">
          Keep this browser tab open until the upload finishes. You can use other pages meanwhile;
          the bar at the top shows how far it has got.
        </p>
      )}
      {transfer?.error && (
        <p role="alert" className="notice error">
          {transfer.error}
        </p>
      )}
      {resumable && (
        <div className="notice after-import-resume">
          <p>
            {transfer?.error ? 'The upload stopped.' : 'Some files have not been uploaded yet.'}{' '}
            Choose the same folder or files again to continue; what was already sent is kept.
          </p>
          <label>
            Reselect folder to resume upload
            <input
              type="file"
              multiple
              {...{ webkitdirectory: '' }}
              onChange={(e) => resume(Array.from(e.target.files || []))}
            />
          </label>
          <label>
            Reselect files to resume upload
            <input
              type="file"
              multiple
              onChange={(e) => resume(Array.from(e.target.files || []))}
            />
          </label>
          {originalFiles.has(key) && (
            <button onClick={() => resume(originalFiles.get(key)!)}>
              Resume with the files chosen before
            </button>
          )}
        </div>
      )}
      {summary && finished && (
        <ImportFinished
          summary={summary}
          session={session}
          members={all}
          collection={collection}
          onReview={onReview}
          onSessionExpired={onSessionExpired}
        />
      )}
      {problems.items.length > 0 && (
        <section className="review-group intake-problems" aria-label="Folders that need you">
          <h3>Needs you</h3>
          <div className="intake-members striped-imports">
            {problems.items.map((m) => (
              <div className="care-row" key={m.position}>
                {memberRow(m)}
              </div>
            ))}
          </div>
          {problems.more && (
            <p>
              <button onClick={() => onReview({ tab: 'needs', intake: session.id })}>
                See all in Review
              </button>
            </p>
          )}
        </section>
      )}
      <section className="after-import-folders" aria-label="Folders in this import">
        <h3>Folders</h3>
        <ImportedMembers
          key={session.id}
          id={session.id}
          members={members}
          cursor={cursor}
          loading={loadingMembers}
          busy={busy}
          onMore={() => {
            setError('');
            setLoadingMembers(true);
            setPageCount(loadedPages + 1);
            setTick((value) => value + 1);
          }}
          onChanged={onChanged}
          onSessionExpired={onSessionExpired}
        >
          {memberRow}
        </ImportedMembers>
      </section>
    </div>
  );
}

// What a finished batch came to: a link to each group in Review, the folders
// that got no FLAC copy, and the offer to remove imported server folders.
function ImportFinished({
  summary,
  session,
  members,
  collection,
  onReview,
  onSessionExpired,
}: {
  summary: S['IntakeReviewSummary'];
  session: Session;
  members?: Member[];
  collection: string;
  onReview: ImportsState['onReview'];
  onSessionExpired: () => void;
}) {
  const needs = summary.needs_you_count + summary.needs_you_imports_count;
  const flac = flacOutcome(session, members ?? []);
  const inboxFolder = members?.find((member) => member.plan.source.kind === 'inbox');
  const inbox = inboxFolder && (inboxFolder.plan.source.label ?? '');
  return (
    <section className="import-finished" aria-label="Import finished">
      <div className="import-finished-groups">
        {needs > 0 && (
          <button
            className="primary"
            onClick={() => onReview({ tab: 'needs', intake: summary.intake_id })}
          >
            Show what needs you ({needs})
          </button>
        )}
        {summary.added_count > 0 && (
          <button onClick={() => onReview({ tab: 'added', intake: summary.intake_id })}>
            Show the {summary.added_count} added
          </button>
        )}
      </div>
      {summary.not_started > 0 && (
        <p>
          {summary.not_started === 1 ? 'One folder' : `${summary.not_started} folders`} couldn’t
          start. {summary.not_started === 1 ? 'It is' : 'They are'} listed under Needs you below,
          with the reason.
        </p>
      )}
      {(flac.names.length > 0 || flac.failed.length > 0) && (
        <div className="import-finished-flac">
          {flac.made > 0 && (
            <p>
              {flac.made === 1
                ? 'A FLAC copy was made for one folder.'
                : `FLAC copies were made for ${flac.made} folders.`}
            </p>
          )}
          {flac.failed.length > 0 && (
            <p>
              The FLAC copy failed for {someNames(flac.failed)}.{' '}
              {flac.failed.length === 1 ? 'It is' : 'They are'} listed under Needs you below;{' '}
              {flac.failed.length === 1 ? 'its' : 'their'} original files are saved.
            </p>
          )}
          {flac.names.length > 0 && (
            <p>
              No FLAC copy for {someNames(flac.names)}:{' '}
              {flac.names.length === 1 ? 'it was' : 'they were'} imported with{' '}
              {flac.names.length === 1 ? 'its' : 'their'} original files only.{' '}
              {flac.reasons.length
                ? flac.reasons.join(' ')
                : 'They already play as they are, or have nothing to play.'}
            </p>
          )}
        </div>
      )}
      {inbox !== undefined && (
        <InboxCleanupOffer
          intake={summary.intake_id}
          collection={collection}
          folder={inbox}
          onSessionExpired={onSessionExpired}
        />
      )}
    </section>
  );
}

type Ingest = S['IngestSummary'];
// Offered once, when the batch is finished: remove the server folder files of
// its imports whose originals are saved. The server lists only finished,
// saved imports whose files are still there, and compares every file with its
// saved original before removing it; a file that differs is left in place.
function InboxCleanupOffer({
  intake,
  collection,
  folder,
  onSessionExpired,
}: {
  intake: string;
  collection: string;
  folder: string;
  onSessionExpired: () => void;
}) {
  const [rows, setRows] = useState<Ingest[]>();
  const [error, setError] = useState('');
  const [idle, setIdle] = useState(false);
  const [version, setVersion] = useState(0);
  // While removing: how many are done and which one is under way. `removed`
  // names the folders whose files are gone.
  const [progress, setProgress] = useState<{ done: number; total: number; current: string }>();
  const [removed, setRemoved] = useState<string[]>([]);
  // One key per import, so a request sent again after a lost answer is not
  // queued twice.
  const keys = useRef(new Map<string, string>());
  const life = useRef(new AbortController());
  useEffect(() => {
    life.current = new AbortController();
    return () => life.current.abort();
  }, []);
  const fail = (e: unknown) => {
    if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
    else setError(requestErrorMessage(e));
  };
  useEffect(() => {
    const controller = new AbortController();
    void (async () => {
      const found: Ingest[] = [];
      let cursor: string | null = null;
      do {
        const page: IntakePage<Ingest> = await api(
          `/ingests?status=inbox_files&intake_id=${intake}&collection_id=${collection}&limit=50${cursor ? '&cursor=' + encodeURIComponent(cursor) : ''}`,
          { signal: controller.signal, operation: 'Read server folder files' },
        );
        found.push(...page.items);
        cursor = page.next_cursor;
      } while (cursor);
      if (!controller.signal.aborted) setRows(found);
    })().catch((e) => {
      if (!controller.signal.aborted) fail(e);
    });
    return () => controller.abort();
  }, [intake, collection, version]);
  // The server removes one server folder's files at a time, so each removal
  // is asked for once the one before it has finished. Leaving the page stops
  // after the current one; the rest are offered again next time.
  async function remove() {
    if (!rows || !idle || progress) return;
    const signal = life.current.signal;
    setError('');
    const failed: string[] = [],
      unknown: string[] = [];
    for (const [index, row] of rows.entries()) {
      if (signal.aborted) return;
      setProgress({ done: index, total: rows.length, current: row.package_name });
      const key = keys.current.get(row.import_id) ?? crypto.randomUUID();
      keys.current.set(row.import_id, key);
      let asked = false;
      try {
        await api(`/ingests/${row.import_id}/inbox-cleanup`, {
          method: 'POST',
          signal,
          headers: { 'Idempotency-Key': key },
          body: JSON.stringify({ source_is_idle: true }),
          operation: 'Remove server folder files',
        });
        keys.current.delete(row.import_id);
        asked = true;
        window.dispatchEvent(new Event('collector-jobs-updated'));
        for (;;) {
          await new Promise((resolve) => setTimeout(resolve, 800));
          const detail = await api<S['IngestDetail']>(`/ingests/${row.import_id}`, { signal });
          const cleanup = detail.inbox_cleanup;
          if (cleanup?.completed) {
            setRemoved((current) => [...current, row.package_name]);
            if (cleanup.retained_files)
              failed.push(
                `${row.package_name}: some files differed from the saved originals and were kept`,
              );
            break;
          }
          if (!cleanup || ['failed', 'cancelled'].includes(cleanup.state)) {
            failed.push(`${row.package_name}: ${cleanup?.error || 'the removal stopped'}`);
            break;
          }
        }
      } catch (e) {
        if (signal.aborted) return;
        if (isApiRequestError(e) && e.code === 'unauthenticated') {
          onSessionExpired();
          return;
        }
        // Once asked, the removal runs on the server whatever happens to this
        // page; the list read again below shows whether it finished.
        if (asked) {
          unknown.push(row.package_name);
          break;
        }
        failed.push(`${row.package_name}: ${requestErrorMessage(e)}`);
      }
    }
    if (failed.length || unknown.length)
      setError(
        [
          failed.length ? `Not removed: ${failed.join('; ')}.` : '',
          unknown.length
            ? `Couldn’t check whether ${someNames(unknown)} was removed; the list below shows what is still there.`
            : '',
        ]
          .filter(Boolean)
          .join(' '),
      );
    setProgress(undefined);
    setIdle(false);
    setVersion((value) => value + 1);
  }
  const shown = progress ? [] : (rows ?? []);
  const total = shown.reduce((sum, row) => sum + row.total_bytes, 0);
  const list = (
    <ul className="inbox-cleanup-list">
      {shown.map((row) => (
        <li key={row.import_id}>
          <strong>{row.package_name}</strong>{' '}
          <small>
            {row.file_count} {row.file_count === 1 ? 'file' : 'files'} · {bytes(row.total_bytes)}
          </small>
        </li>
      ))}
    </ul>
  );
  const place = folder || 'the server folder';
  if (!shown.length && !progress && !removed.length && !error) return null;
  return (
    <section className="inbox-cleanup-offer" aria-label="Remove server folder files">
      {progress && (
        <p role="status">
          Removing {progress.current} from {place} ({progress.done + 1} of {progress.total}). Each
          file is compared with its saved original first. Keep this page open until it finishes; if
          you leave, the rest stay in the server folder and are listed under Settings → This
          collection → Storage.
        </p>
      )}
      {!progress && removed.length > 0 && (
        <p role="status">
          Removed {someNames(removed)} from {place}.
        </p>
      )}
      {error && (
        <p role="alert" className="notice error">
          {error}
        </p>
      )}
      {shown.length > 0 && (
        <>
          <h3>{cleanupQuestion(shown.length, folder)}</h3>
          <p>
            {shown.length === 1 ? 'Its original files are' : 'Their original files are'} saved in
            the collection, so the {shown.length === 1 ? 'copy' : 'copies'} in the server folder{' '}
            {shown.length === 1 ? 'is' : 'are'} no longer needed ({bytes(total)}). Nothing else in
            the server folder is touched, and a file that differs from its saved original stays
            where it is.
          </p>
          {shown.length <= 5 ? (
            list
          ) : (
            <details>
              <summary>The {shown.length} folders</summary>
              {list}
            </details>
          )}
          <label className="inline-check">
            <input
              type="checkbox"
              checked={idle}
              onChange={(event) => setIdle(event.target.checked)}
            />{' '}
            Nothing is still copying into or editing{' '}
            {shown.length === 1 ? 'this folder' : 'these folders'}
          </label>
          <button disabled={!idle} onClick={() => void remove()}>
            {cleanupButton(shown.length)}
          </button>
        </>
      )}
    </section>
  );
}

// Email receipts waiting to be recorded on the entry their import made. They
// are read from this browser's saved records, so they survive a reload or a
// restart, and each record is removed only once it has an answer. Shown on
// every view of Add; `intake` puts the open import's receipt first.
export function ReceiptsWaiting({
  userId,
  intake,
  onQuery,
}: {
  userId: string;
  intake: string;
  onQuery: ImportsState['onQuery'];
}) {
  type Row = { waiting: WaitingReceipt; outcome?: ReceiptOutcome; trouble?: string };
  const [rows, setRows] = useState<Row[]>([]);
  const [version, setVersion] = useState(0);
  useEffect(() => {
    const changed = () => setVersion((value) => value + 1);
    window.addEventListener('collector-receipt-waiting', changed);
    return () => window.removeEventListener('collector-receipt-waiting', changed);
  }, []);
  useEffect(() => {
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    const request: Request = (path, init) => api(path, { ...init, signal: controller.signal });
    const show = (row: Row) =>
      setRows((current) => [
        ...current.filter((other) => other.waiting.intake !== row.waiting.intake),
        row,
      ]);
    const round = async () => {
      let saved: WaitingReceipt[];
      try {
        saved = await listDrafts<WaitingReceipt>(receiptPrefix(userId));
      } catch {
        return;
      }
      let left = false;
      for (const waiting of saved) {
        if (controller.signal.aborted) return;
        try {
          const outcome = await settleReceipt(request, waiting);
          if (controller.signal.aborted) return;
          if (outcome.kind === 'waiting') {
            left = true;
            show({ waiting });
            continue;
          }
          // Only now, with an answer, is the record removed.
          const key = receiptKey(userId, waiting.intake);
          if (await loadDraft(key)) await saveDraft(key, undefined);
          show({ waiting, outcome });
        } catch (e) {
          if (controller.signal.aborted) return;
          if (isApiRequestError(e) && e.code === 'unauthenticated') return;
          left = true;
          show({ waiting, trouble: requestErrorMessage(e) });
        }
      }
      if (left && !controller.signal.aborted) timer = setTimeout(() => void round(), 4000);
    };
    void round();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [userId, version]);
  // Forgets the receipt's record only: the receipt stays in Email receipts.
  async function stopWaiting(waiting: WaitingReceipt) {
    await saveDraft(receiptKey(userId, waiting.intake), undefined);
    setRows((current) =>
      current.map((row) =>
        row.waiting.intake === waiting.intake
          ? {
              waiting,
              outcome: {
                kind: 'not-recorded',
                reason:
                  'Not waiting for this import any more. The receipt is still in Email receipts.',
              },
            }
          : row,
      ),
    );
  }
  if (!rows.length) return null;
  const ordered = [...rows].sort(
    (a, b) => Number(b.waiting.intake === intake) - Number(a.waiting.intake === intake),
  );
  return (
    <div className="receipts-waiting" role="group" aria-label="Email receipts for imports">
      {ordered.map(({ waiting, outcome, trouble }) => {
        const name = <strong>{waiting.receipt.title}</strong>;
        const store = waiting.receipt.store ? ` (${waiting.receipt.store})` : '';
        if (outcome?.kind === 'recorded')
          return (
            <p key={waiting.intake} role="status" className="notice">
              Recorded the receipt for {name}
              {store} on <strong>{outcome.item.title}</strong>.{' '}
              <button
                type="button"
                onClick={() =>
                  window.dispatchEvent(
                    new CustomEvent('collector-open-entry', {
                      detail: { item: outcome.item.id, collection: outcome.item.collection_id },
                    }),
                  )
                }
              >
                Open {outcome.item.title}
              </button>
            </p>
          );
        if (outcome?.kind === 'not-recorded')
          return (
            <p key={waiting.intake} role="status" className="notice">
              Receipt for {name}
              {store}: {outcome.reason}{' '}
              <button type="button" onClick={() => onQuery({ item: '', tab: 'receipts' })}>
                Open Email receipts
              </button>
            </p>
          );
        return (
          <p key={waiting.intake} role="status" className="notice">
            The receipt for {name}
            {store} is recorded on its entry once the import has made it, while Add is open in this
            browser.{trouble ? ` Couldn’t check just now (${trouble}); trying again.` : ''}{' '}
            <button type="button" onClick={() => void stopWaiting(waiting)}>
              Stop waiting
            </button>
          </p>
        );
      })}
    </div>
  );
}
