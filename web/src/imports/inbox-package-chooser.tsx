import MoreButton from '../shared/more-button';
import { SearchInput } from '../shared/search-input';
// The folders inside one server folder, searchable, to tick for a check.
// Each folder inside is one thing to import. Owned by chunk A3.
import React, { useEffect, useRef, useState, api, requestErrorMessage } from '@collector/runtime';
import { folderListNotice } from './add-sources-model';

type Page = { items: string[]; next_cursor: string | null };
export default function InboxPackageChooser({
  collectionId,
  label,
  selected,
  onSelect,
  disabled = false,
  multiple = false,
}: {
  collectionId: string;
  label: string;
  selected: string[];
  onSelect: (value: string[]) => void;
  disabled?: boolean;
  multiple?: boolean;
}) {
  const [query, setQuery] = useState('');
  const [rows, setRows] = useState<string[]>([]);
  const [cursor, setCursor] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const [revision, setRevision] = useState(0);
  const [answered, setAnswered] = useState('');
  const listKey = `${collectionId}|${label}|${query}|${revision}`;
  const moreController = useRef<AbortController | null>(null);
  useEffect(() => {
    setRows([]);
    setCursor(null);
    onSelect([]);
  }, [label]);
  useEffect(() => {
    moreController.current?.abort();
    if (!label) return;
    const controller = new AbortController();
    const timer = setTimeout(async () => {
      setLoading(true);
      setError('');
      try {
        const params = new URLSearchParams({ search: query, limit: '50' });
        const page = await api<Page>(
          `/collections/${collectionId}/inboxes/${encodeURIComponent(label)}/packages?${params}`,
          { signal: controller.signal },
        );
        if (!controller.signal.aborted) {
          setRows(page.items);
          setCursor(page.next_cursor);
          setAnswered(listKey);
        }
      } catch (e) {
        if (!controller.signal.aborted) setError(requestErrorMessage(e));
      } finally {
        if (!controller.signal.aborted) setLoading(false);
      }
    }, 180);
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [collectionId, label, query, revision]);
  async function more() {
    if (!cursor || loading) return;
    moreController.current?.abort();
    const controller = new AbortController();
    moreController.current = controller;
    setLoading(true);
    setError('');
    try {
      const params = new URLSearchParams({ search: query, cursor, limit: '50' });
      const page = await api<Page>(
        `/collections/${collectionId}/inboxes/${encodeURIComponent(label)}/packages?${params}`,
        { signal: controller.signal },
      );
      if (!controller.signal.aborted) {
        setRows((current) => [...current, ...page.items.filter((item) => !current.includes(item))]);
        setCursor(page.next_cursor);
      }
    } catch (e) {
      if (!controller.signal.aborted) setError(requestErrorMessage(e));
    } finally {
      if (!controller.signal.aborted) setLoading(false);
    }
  }
  const shownSelected = rows.filter((name) => selected.includes(name)).length;
  const allShown = rows.length > 0 && shownSelected === rows.length;
  const selectAll = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (selectAll.current) selectAll.current.indeterminate = shownSelected > 0 && !allShown;
  }, [shownSelected, allShown]);
  return (
    <section className="inbox-package-chooser" aria-label="Folders in the server folder">
      <label>
        Search folders
        <SearchInput
          value={query}
          disabled={disabled || !label}
          onChange={(e) => {
            setQuery(e.target.value);
            setRows([]);
            setCursor(null);
          }}
          onClear={() => {
            setQuery('');
            setRows([]);
            setCursor(null);
          }}
        />
      </label>
      <div className="inbox-package-toolbar">
        {multiple && rows.length > 0 && (
          <label className="inbox-package-option">
            <input
              ref={selectAll}
              type="checkbox"
              checked={allShown}
              disabled={disabled || loading}
              onChange={(event) =>
                onSelect(
                  event.target.checked
                    ? [...new Set([...selected, ...rows])]
                    : selected.filter((name) => !rows.includes(name)),
                )
              }
            />
            <span>Tick all shown</span>
          </label>
        )}
        <span className="muted" role="status">
          {rows.length} shown{cursor ? ' · more available' : ''} · {selected.length} ticked
        </span>
        {multiple && selected.length > 0 && (
          <button type="button" disabled={disabled} onClick={() => onSelect([])}>
            Clear ticks
          </button>
        )}
      </div>
      {(() => {
        const notice = label
          ? folderListNotice({
              answered: !loading && answered === listKey,
              failed: !!error,
              count: rows.length,
              query,
            })
          : null;
        return notice === 'loading' ? (
          <p role="status">Searching folders…</p>
        ) : (
          notice && (
            <p>{notice === 'no_match' ? 'No matching folders.' : 'This server folder is empty.'}</p>
          )
        );
      })()}
      {error && (
        <p role="alert" className="notice error">
          {error}{' '}
          <button type="button" onClick={() => setRevision((value) => value + 1)}>
            Retry
          </button>
        </p>
      )}
      <div className="inbox-package-results">
        {rows.map((name) => (
          <label className="inbox-package-option" key={name}>
            <input
              type={multiple ? 'checkbox' : 'radio'}
              name={multiple ? undefined : 'inbox-package'}
              checked={selected.includes(name)}
              disabled={disabled}
              onChange={(e) =>
                onSelect(
                  multiple
                    ? e.target.checked
                      ? [...selected, name]
                      : selected.filter((value) => value !== name)
                    : [name],
                )
              }
            />
            <span>{name}</span>
          </label>
        ))}
      </div>
      {cursor && (
        <MoreButton
          loading={loading}
          loadingText="Loading folders…"
          disabled={disabled}
          onClick={() => void more()}
        >
          More folders
        </MoreButton>
      )}
    </section>
  );
}
