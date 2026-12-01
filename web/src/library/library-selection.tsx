import React, {
  useEffect,
  useRef,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
  collectionType,
} from '../shared/runtime';
import type { components } from '../generated/api';
import { LazyManagement } from '@collector/runtime';
import CollectionListChooser from './collection-list-chooser';
import {
  counted,
  maxGrouped,
  moreToTick,
  prune,
  selectedRows,
  selectionActions,
  tickAll,
  tickable,
  toggle as toggleTick,
  maxSelected,
  type Ticks,
  type TypeFacts,
} from './library-selection-model';
import type { BrowseLocation } from '../shell/browse-navigation';

// Ticking Library rows to act on several entries at once: Add to list,
// Group as one album and Remove. Owned by chunk L3; the rules are in
// library-selection-model.ts.
//
// Every action uses the path the single-entry version uses:
// - Add to list: the same list dialog, which adds every ticked entry in one
//   change to the list (all of them or none).
// - Group as one album: the same grouping screen and server routes Review
//   and the Add check step use, opened here with the ticked entries.
// - Remove: hides each entry with the same remove request as the entry
//   page's Remove or delete. It never deletes for good. Each entry is removed
//   on its own, so a failure part way leaves the others removed and
//   restorable; Undo restores them the same way.
//
// Ticks are offered only where curation is allowed and to people who may
// edit the row. A new collection, search or filter clears them; a new sort
// keeps them, including ticked rows the new order hasn't loaded yet (the
// count and every action still include those).

type LibraryRow = components['schemas']['LibraryEntry'];
type Item = components['schemas']['PresentedItem'];
type GroupResult = components['schemas']['AlbumGroupResult'];
type RemovedEntries = {
  removed: Item[];
  already: { id: string; title: string }[];
  failed: { entry: { id: string; title: string }; message: string }[];
};
// What the page says after an action, with the way to undo it.
type Notice = {
  text: string;
  error?: boolean;
  undo?: { label: string; run: () => Promise<string> };
  showRemoved?: boolean;
};

const typeFacts = (module: string): TypeFacts => {
  const type = collectionType(module);
  return { albumGroups: !!type.albumGroups, noun: type.nouns.entry };
};

export type Selection = ReturnType<typeof useLibrarySelection>;

// `settled`: the rows are the current list's; `complete`: every page of it
// is loaded, so a ticked row missing from it has left the list.
export function useLibrarySelection({
  scope,
  rows,
  curation,
  settled,
  complete,
}: {
  scope: string;
  rows: LibraryRow[];
  curation: boolean;
  settled: boolean;
  complete: boolean;
}) {
  const [ids, setIds] = useState<Ticks<LibraryRow>>(() => new Map());
  const [notice, setNotice] = useState<Notice>();
  // Said to screen readers when the count changes.
  const [spoken, setSpoken] = useState('');
  const lastScope = useRef(scope);
  useEffect(() => {
    if (lastScope.current === scope) return;
    lastScope.current = scope;
    setIds((current) => {
      if (current.size) setSpoken('Selection cleared.');
      return current.size ? new Map() : current;
    });
    setNotice(undefined);
  }, [scope]);
  // Rows that have left the list since (removed elsewhere, say) lose their tick.
  useEffect(() => {
    if (settled) setIds((current) => prune(current, rows, curation, complete));
  }, [rows, settled, complete, curation]);
  const selected = selectedRows(rows, ids, curation);
  const actions = selectionActions(selected, typeFacts);
  function speak(next: Ticks<LibraryRow>, refused = false) {
    const count = selectedRows(rows, next, curation).length;
    setSpoken(
      refused
        ? `You can tick up to ${maxSelected} entries at a time.`
        : count
          ? `${count} selected.`
          : 'Selection cleared.',
    );
  }
  function change(next: Ticks<LibraryRow>, refused = false) {
    setIds(next);
    speak(next, refused);
  }
  return {
    ids,
    selected,
    actions,
    notice,
    setNotice,
    spoken,
    // Whether this row offers a tick at all.
    offers: (row: LibraryRow) => tickable(row, curation),
    available: rows.filter((row) => tickable(row, curation)).length,
    // Ticked rows the list doesn't show right now (after a new sort).
    notShown: ((shown) => selected.filter((row) => !shown.has(row.id)).length)(
      new Set(rows.map((row) => row.id)),
    ),
    moreToTick: moreToTick(ids, rows, curation),
    toggle(row: LibraryRow, on: boolean) {
      const next = toggleTick(ids, row, on);
      change(next, on && next === ids);
    },
    tickAll() {
      change(tickAll(ids, rows, curation));
    },
    clear() {
      change(new Map());
    },
  };
}

type BarProps = {
  selection: Selection;
  userId: string;
  onNavigate: (change: Partial<BrowseLocation>, replace?: boolean) => void;
  onRefresh: () => void;
  onSessionExpired: () => void;
};

// The bar for the ticked rows, the count read out as it changes, and what
// was done last with its Undo.
export default function LibrarySelection({
  selection,
  userId,
  onNavigate,
  onRefresh,
  onSessionExpired,
}: BarProps) {
  const { selected, actions, notice, setNotice, spoken } = selection;
  const [dialog, setDialog] = useState<'list' | 'remove'>();
  const [busy, setBusy] = useState(false);
  const count = actions.count;
  const first = selected[0];
  const hint = 'library-selection-hint';
  const listLabel = count === 1 && first ? first.title : counted(count, actions.noun);
  function failed(error: unknown) {
    if (isApiRequestError(error) && error.code === 'unauthenticated') onSessionExpired();
    else setNotice({ error: true, text: requestErrorMessage(error) });
  }
  function removed({ removed, already }: RemovedEntries) {
    setDialog(undefined);
    if (!removed.length && !already.length) return;
    selection.clear();
    onRefresh();
    // Entries someone else had already removed are left out of Undo: this
    // action didn't remove them, so it must not restore them.
    const before = already.length
      ? ` ${already.length === 1 ? `“${already[0].title}” was` : `${counted(already.length, actions.noun)} were`} already removed.`
      : '';
    if (!removed.length) {
      setNotice({ showRemoved: true, text: `Nothing removed.${before}` });
      return;
    }
    const noun = removed.length === 1 ? '' : ` ${counted(removed.length, actions.noun)}`;
    setNotice({
      showRemoved: true,
      text:
        (removed.length === 1
          ? `Removed “${removed[0].title}”. It’s under Removed entries.`
          : `Removed${noun}. They’re under Removed entries.`) + before,
      undo: {
        label: 'Undo',
        run: async () => {
          // Restores each the way an entry page's Restore does.
          let restored = 0;
          const problems: string[] = [];
          for (const item of removed) {
            try {
              let current = item;
              try {
                await api(`/items/${encodeURIComponent(item.id)}/restore`, {
                  method: 'POST',
                  body: JSON.stringify({ expected_revision: current.revision }),
                });
              } catch (error) {
                if (!(isApiRequestError(error) && error.status === 409)) throw error;
                current = await api<Item>(`/items/${encodeURIComponent(item.id)}`);
                if (current.deleted)
                  await api(`/items/${encodeURIComponent(item.id)}/restore`, {
                    method: 'POST',
                    body: JSON.stringify({ expected_revision: current.revision }),
                  });
              }
              restored++;
            } catch (error) {
              if (isApiRequestError(error) && error.code === 'unauthenticated') throw error;
              problems.push(`“${item.title}”: ${requestErrorMessage(error)}`);
            }
          }
          if (problems.length)
            throw new Error(
              `Restored ${restored} of ${removed.length}. Not restored: ${problems.join('; ')}`,
            );
          return removed.length === 1
            ? `Restored “${removed[0].title}”.`
            : `Restored ${counted(removed.length, actions.noun)}.`;
        },
      },
    });
  }
  async function undo(run: () => Promise<string>) {
    setBusy(true);
    try {
      const text = await run();
      setNotice({ text });
    } catch (error) {
      failed(error);
    } finally {
      setBusy(false);
      onRefresh();
    }
  }
  // The bar and the last action's notice share one strip after the rows. It
  // sticks to the bottom of the screen (above the player) while the list
  // scrolls, so ticking a row never pushes the rows down, and at the end of
  // the list it sits after the last row instead of covering it. Nothing shows
  // until a row is ticked or an action has something to say.
  return (
    <>
      <p role="status" className="selection-spoken">
        {spoken}
      </p>
      {(notice || count > 0) && (
        <div className="library-selection-dock">
          {notice && (
            <div
              role={notice.error ? 'alert' : 'status'}
              className={`notice library-selection-notice ${notice.error ? 'error' : ''}`}
            >
              <span>{notice.text}</span>
              {notice.undo && (
                <button type="button" disabled={busy} onClick={() => void undo(notice.undo!.run)}>
                  {busy ? 'Undoing…' : notice.undo.label}
                </button>
              )}
              {notice.showRemoved && (
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => {
                    setNotice(undefined);
                    onNavigate({ filter: 'removed', item: '' });
                  }}
                >
                  Show removed entries
                </button>
              )}
              <button
                type="button"
                disabled={busy}
                aria-label="Dismiss"
                onClick={() => setNotice(undefined)}
              >
                ×
              </button>
            </div>
          )}
          {count > 0 && (
            <div
              className="library-selection"
              role="region"
              aria-label="Ticked entries"
              onKeyDown={(event) => {
                if (event.key === 'Escape') {
                  event.preventDefault();
                  selection.clear();
                }
              }}
            >
              <strong>
                {count} selected
                {selection.notShown > 0 && (
                  <span className="muted">, {selection.notShown} not shown</span>
                )}
              </strong>
              {selection.moreToTick && (
                <button
                  type="button"
                  aria-label={`Select all ${Math.min(selection.available, maxSelected)} shown`}
                  onClick={selection.tickAll}
                >
                  <span className="wide-label">
                    Select all {Math.min(selection.available, maxSelected)} shown
                  </span>
                  <span className="narrow-label">All</span>
                </button>
              )}
              <span className="library-selection-actions">
                <button
                  type="button"
                  disabled={!actions.oneCollection}
                  aria-describedby={!actions.oneCollection ? hint : undefined}
                  onClick={() => setDialog('list')}
                >
                  Add to list
                </button>
                {actions.groupOffered && (
                  <button
                    type="button"
                    disabled={!!actions.groupReason}
                    aria-describedby={actions.groupReason ? hint : undefined}
                    aria-label="Group as one album"
                    onClick={() => {
                      setNotice(undefined);
                      onNavigate(
                        { group: selected.map((row) => row.id).join(','), item: '' },
                        true,
                      );
                    }}
                  >
                    <span className="wide-label">Group as one album</span>
                    <span className="narrow-label">Group</span>
                  </button>
                )}
                <button type="button" onClick={() => setDialog('remove')}>
                  Remove
                </button>
                <button type="button" aria-label="Clear selection" onClick={selection.clear}>
                  <span className="wide-label">Clear selection</span>
                  <span className="narrow-label">Clear</span>
                </button>
              </span>
              {(!actions.oneCollection || actions.groupReason) && (
                <small id={hint} className="muted">
                  {!actions.oneCollection
                    ? `Tick ${actions.noun.many} from one collection to add them to a list${actions.groupOffered ? ' or group them' : ''}.`
                    : actions.groupReason}
                </small>
              )}
            </div>
          )}
        </div>
      )}
      {dialog === 'list' && first && (
        <CollectionListChooser
          key={selected.map((row) => row.id).join(',')}
          userId={userId}
          collectionId={first.collection_id}
          itemId={first.id}
          itemIds={selected.map((row) => row.id)}
          kind={collectionType(first.module).lists.whole}
          label={listLabel}
          onClose={() => setDialog(undefined)}
          onOpen={(list) => {
            setDialog(undefined);
            onNavigate({ page: 'lists', collection: first.collection_id, list, item: '' });
          }}
          onSessionExpired={onSessionExpired}
        />
      )}
      {dialog === 'remove' && (
        <LazyManagement
          name="curation"
          part="RemoveEntriesDialog"
          props={{
            entries: selected.map((row) => ({ id: row.id, title: row.title })),
            noun: actions.noun,
            onClose: () => setDialog(undefined),
            onDone: removed,
            onSessionExpired,
          }}
        />
      )}
    </>
  );
}

// The grouping screen for the ticked entries, in place of the list while the
// address names them (`group`), so a reload keeps it. It is the same
// screen Review opens. Opening, leaving and finishing it replace the
// address rather than adding to history, so Back never reopens it.
export function LibraryGrouping({
  ids,
  userId,
  selection,
  onNavigate,
  onRefresh,
  onSessionExpired,
}: {
  ids: string;
  userId: string;
  selection: Selection;
  onNavigate: BarProps['onNavigate'];
  onRefresh: () => void;
  onSessionExpired: () => void;
}) {
  const [items, setItems] = useState<Item[]>();
  const [error, setError] = useState('');
  useEffect(() => {
    const list = ids.split(',').filter(Boolean);
    setItems(undefined);
    setError('');
    if (list.length < 2 || list.length > maxGrouped) {
      setError(`Choose 2 to ${maxGrouped} entries to group.`);
      return;
    }
    const controller = new AbortController();
    Promise.all(
      list.map((id) =>
        api<Item>(`/items/${encodeURIComponent(id)}`, { signal: controller.signal }),
      ),
    )
      .then((found) => {
        if (controller.signal.aborted) return;
        if (found.some((item) => !collectionType(item.domain.module).albumGroups))
          setError('These entries can’t be combined into one.');
        else if (new Set(found.map((item) => item.collection_id)).size > 1)
          setError('Entries from different collections can’t be combined.');
        else setItems(found);
      })
      .catch((e) => {
        if (controller.signal.aborted) return;
        if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
        else setError(requestErrorMessage(e));
      });
    return () => controller.abort();
  }, [ids]);
  function completed(destination: string, result: GroupResult) {
    selection.clear();
    onRefresh();
    const title = items?.find((item) => item.id === destination)?.title;
    selection.setNotice({
      text: `Combined ${counted(result.sources.length + 1, typeFactsOf(items))} into ${title ? `“${title}”` : 'one'}.`,
      undo: {
        label: 'Undo album grouping',
        run: async () => {
          await api(`/album-groups/${encodeURIComponent(result.group_id)}/undo`, {
            method: 'POST',
          });
          return 'The entries are separate again.';
        },
      },
    });
    onNavigate({ group: '', item: destination }, true);
  }
  if (error)
    return (
      <div className="notice error" role="alert">
        {error}{' '}
        <button type="button" onClick={() => onNavigate({ group: '' }, true)}>
          Back to the list
        </button>
      </div>
    );
  if (!items)
    return (
      <p role="status" className="muted">
        Loading the entries to combine…
      </p>
    );
  return (
    <div className="library-grouping">
      <LazyManagement
        name="curation"
        part="AlbumGrouping"
        props={{
          items,
          userId,
          focusOnOpen: true,
          onCancel: () => onNavigate({ group: '' }, true),
          onCompleted: completed,
        }}
      />
    </div>
  );
}
function typeFactsOf(items: Item[] | undefined) {
  return collectionType(items?.[0]?.domain.module).nouns.entry;
}
