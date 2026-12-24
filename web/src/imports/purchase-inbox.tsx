import React, {
  useEffect,
  useState,
  useRef,
  api,
  requestErrorMessage,
  isApiRequestError,
  retainUnchanged,
} from '@collector/runtime';
import type { components } from '../generated/api';
import { receiptPurchase, type ReceiptFiles } from './add-sources-model';
import { SearchInput } from '../shared/search-input';
import { purchaseStatusLabel } from '../shared/presentation-labels';
type Suggestion = components['schemas']['PurchaseSuggestion'];
type Purchase = components['schemas']['PurchaseOrder'];
type Inbox = components['schemas']['PurchaseInbox'];
type Item = components['schemas']['PresentedItem'];
type Row = components['schemas']['LibraryEntry'];
// Add → Email receipts: receipts found in mail, waiting for someone to record
// or dismiss them. Recording one can lead on to adding its files; "Add its
// files" goes to the files first. The mail connection that finds them is in
// Settings → This collection → Email receipts (mail-connection.tsx).
// `noun` is the collection type's word for one entry.
export type Props = {
  userId: string;
  collection: string;
  canCurate: boolean;
  canCreate: boolean;
  noun: string;
  onSessionExpired: () => void;
  onChanged: () => void;
  onAddFiles: (receipt: ReceiptFiles) => void;
  onAddFilesTo: (item: string) => void;
};
const labels: Record<string, string> = {
  amazon_jp: 'Amazon Japan',
  joshin: 'Joshin',
  square_enix: 'Square Enix e-STORE',
  nintendo: 'Nintendo eShop',
  steam: 'Steam',
};
const views: Record<string, string> = {
  pending: 'Needs you',
  accepted: 'Recorded',
  dismissed: 'Dismissed',
  all: 'All receipts',
};
const emptyViews: Record<string, string> = {
  pending: 'No receipts need you.',
  accepted: 'No recorded receipts.',
  dismissed: 'No dismissed receipts.',
  all: 'No receipts yet.',
};
// Every receipt is found the same way, so it gets the same advice. The
// sentence the server stores with each receipt is older wording and is not
// shown.
const checkReceipt =
  'Check the original email, then confirm the title, edition, platform, order reference and status. A sender’s name alone doesn’t prove a purchase.';
export default function PurchaseInbox({
  userId,
  collection,
  canCurate,
  canCreate,
  noun,
  onSessionExpired,
  onChanged,
  onAddFiles,
  onAddFilesTo,
}: Props) {
  // The receipt just recorded, so the page can say what to do next.
  const [recorded, setRecorded] = useState<{ receipt: string; item: Item }>();
  const [inbox, setInbox] = useState<Inbox>({ items: [], next_cursor: null }),
    [error, setError] = useState(''),
    [busy, setBusy] = useState(false),
    [revision, setRevision] = useState(0),
    [selected, setSelected] = useState<string>(),
    [view, setView] = useState('pending');
  useEffect(() => setRecorded(undefined), [userId, collection, view]);
  const controller = useRef<AbortController | null>(null);
  const loadedPages = useRef(1);
  function failure(e: unknown) {
    if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
    else setError(requestErrorMessage(e));
  }
  useEffect(() => {
    const c = new AbortController();
    controller.current = c;
    loadedPages.current = 1;
    setInbox({ items: [], next_cursor: null });
    setSelected(undefined);
    setError('');
    setBusy(true);
    (collection && canCurate
      ? api<Inbox>(`/collections/${collection}/purchase-inbox?view=${view}`, { signal: c.signal })
      : Promise.resolve({ items: [], next_cursor: null })
    )
      .then((i) => {
        if (!c.signal.aborted) setInbox(i);
      })
      .catch((e) => {
        if (!c.signal.aborted) failure(e);
      })
      .finally(() => {
        if (!c.signal.aborted) setBusy(false);
      });
    return () => c.abort();
  }, [userId, collection, canCurate, revision, view]);
  useEffect(() => {
    if (!collection || !canCurate || selected || busy) return;
    const c = new AbortController();
    const path = `/collections/${collection}/purchase-inbox?view=${view}`;
    let timer = setTimeout(poll, 60000);
    async function poll() {
      try {
        const items: Suggestion[] = [];
        let cursor: string | null = null;
        for (let index = 0; index < loadedPages.current; index++) {
          const page: Inbox = await api<Inbox>(
            cursor ? `${path}&after=${encodeURIComponent(cursor)}` : path,
            { signal: c.signal },
          );
          c.signal.throwIfAborted();
          items.push(...page.items);
          cursor = page.next_cursor ?? null;
          if (!cursor) break;
        }
        setInbox((current) => retainUnchanged(current, { items, next_cursor: cursor }));
        setError('');
      } catch (e) {
        if (!c.signal.aborted) {
          if (isApiRequestError(e) && [401, 403, 404].includes(e.status))
            setInbox({ items: [], next_cursor: null });
          failure(e);
        }
      } finally {
        if (!c.signal.aborted) timer = setTimeout(poll, 60000);
      }
    }
    return () => {
      c.abort();
      clearTimeout(timer);
    };
  }, [userId, collection, canCurate, revision, view, selected, busy]);
  async function more() {
    if (!inbox.next_cursor) return;
    const signal = controller.current?.signal;
    setBusy(true);
    try {
      const next = await api<Inbox>(
        `/collections/${collection}/purchase-inbox?view=${view}&after=${encodeURIComponent(inbox.next_cursor)}`,
        { signal },
      );
      if (signal?.aborted) return;
      loadedPages.current++;
      setInbox((i) => ({ items: [...i.items, ...next.items], next_cursor: next.next_cursor }));
    } catch (e) {
      if (!signal?.aborted) failure(e);
    } finally {
      if (!signal?.aborted) setBusy(false);
    }
  }
  const items = inbox.items.filter(
    (s) =>
      view === 'all' ||
      (view === 'pending' && !s.dismissed && !s.accepted_item) ||
      (view === 'accepted' && s.accepted_item) ||
      (view === 'dismissed' && s.dismissed),
  );
  const store = (s: Suggestion) => labels[s.purchase.retailer] || s.purchase.retailer;
  // What a receipt brings to Add, from the details as the person last corrected them.
  const receiptFiles = (s: Suggestion, purchase: Purchase): ReceiptFiles => ({
    id: s.id,
    title: purchase.title.trim() || s.purchase.title,
    store: store(s),
    purchase: receiptPurchase(purchase, store(s)),
    order: purchase,
    revision: s.revision || 0,
    collection: s.collection_id,
  });
  function done(item?: Item, receipt?: string) {
    setSelected(undefined);
    setRecorded(item && receipt ? { receipt, item } : undefined);
    setRevision((v) => v + 1);
    onChanged();
  }
  return (
    <section className="purchase-workspace" aria-label="Receipts">
      {!collection ? (
        <p>Select a collection.</p>
      ) : !canCurate ? (
        <p>You need Curator access to record purchases here.</p>
      ) : (
        <>
          <div className="purchase-toolbar">
            <label>
              Show
              <select
                aria-label="Receipts to show"
                value={view}
                onChange={(e) => setView(e.target.value)}
              >
                {Object.entries(views).map(([value, text]) => (
                  <option key={value} value={value}>
                    {text}
                  </option>
                ))}
              </select>
            </label>
            <button disabled={busy} onClick={() => setRevision((v) => v + 1)}>
              Refresh
            </button>
          </div>
          {recorded && (
            <p className="notice purchase-next" role="status">
              Recorded on <strong>{recorded.item.title}</strong>.{' '}
              <span className="purchase-next-actions">
                <button type="button" onClick={() => onAddFilesTo(recorded.item.id)}>
                  Add files to it
                </button>
                <button
                  type="button"
                  onClick={() =>
                    window.dispatchEvent(
                      new CustomEvent('collector-open-entry', {
                        detail: { item: recorded.item.id, collection: recorded.item.collection_id },
                      }),
                    )
                  }
                >
                  Open {recorded.item.title}
                </button>
              </span>
            </p>
          )}
          {items.map((s) => (
            <article className="purchase-suggestion" key={s.id}>
              <header>
                <div>
                  <h2>{s.purchase.title}</h2>
                  <p>
                    {store(s)} · {purchaseStatusLabel(s.purchase.status)} ·{' '}
                    {new Date(s.purchase.observed_at).toLocaleDateString()}
                  </p>
                </div>
                <span>
                  {s.accepted_item ? 'Recorded' : s.dismissed ? 'Dismissed' : 'Needs you'}
                </span>
              </header>
              <ReceiptSource suggestion={s} />
              <p>
                {[
                  s.purchase.platform,
                  s.purchase.edition,
                  s.purchase.format !== 'unknown' ? s.purchase.format : '',
                  s.purchase.order_reference ? `Order ${s.purchase.order_reference}` : '',
                ]
                  .filter(Boolean)
                  .join(' · ')}
              </p>
              {s.accepted_item && (
                <p>
                  <button type="button" onClick={() => onAddFilesTo(s.accepted_item!)}>
                    Add files to it
                  </button>
                </p>
              )}
              {(s.accepted_item || s.dismissed) && (
                <RecoveryActions
                  key={`${userId}:${collection}:${s.id}`}
                  suggestion={s}
                  signal={controller.current?.signal}
                  onOpen={() => setSelected(s.id)}
                  onDone={() => done()}
                  onFailure={failure}
                />
              )}{' '}
              {!s.accepted_item && !s.dismissed && (
                <>
                  {(s.matches || []).length > 0 && (
                    <p className="notice">
                      You may already have this: {(s.matches || []).length} similar{' '}
                      {(s.matches || []).length === 1 ? 'entry' : 'entries'}.
                    </p>
                  )}
                  {selected === s.id ? (
                    <Review
                      key={`${userId}:${collection}:${s.id}`}
                      suggestion={s}
                      canCreate={canCreate}
                      noun={noun}
                      signal={controller.current?.signal}
                      onCancel={() => setSelected(undefined)}
                      onDone={(item) => done(item, s.id)}
                      onAddFiles={(edited) => onAddFiles(receiptFiles(s, edited))}
                      onFailure={failure}
                    />
                  ) : (
                    <div className="purchase-actions">
                      <button onClick={() => setSelected(s.id)}>Record purchase</button>
                      <button type="button" onClick={() => onAddFiles(receiptFiles(s, s.purchase))}>
                        Add its files
                      </button>
                    </div>
                  )}
                </>
              )}
            </article>
          ))}
          {!busy && !items.length && <p>{emptyViews[view]}</p>}
          {inbox.next_cursor && (
            <button disabled={busy} onClick={() => void more()}>
              More receipts
            </button>
          )}
        </>
      )}
      {busy && <p role="status">Loading receipts…</p>}
      {error && (
        <p role="alert" className="notice error">
          {error}
        </p>
      )}
    </section>
  );
}
function Review({
  suggestion: s,
  canCreate,
  noun,
  signal,
  onCancel,
  onDone,
  onAddFiles,
  onFailure,
}: {
  suggestion: Suggestion;
  canCreate: boolean;
  noun: string;
  signal?: AbortSignal;
  onCancel: () => void;
  onDone: (item?: Item) => void;
  onAddFiles: (purchase: Purchase) => void;
  onFailure: (e: unknown) => void;
}) {
  const [purchase, setPurchase] = useState<Purchase>(s.purchase),
    [search, setSearch] = useState(s.purchase.title),
    [rows, setRows] = useState<Row[]>([]),
    [target, setTarget] = useState<Item>(),
    [order, setOrder] = useState(''),
    [intentional, setIntentional] = useState(false),
    [busy, setBusy] = useState(false),
    [error, setError] = useState('');
  const createId = useRef(crypto.randomUUID());
  const lifecycle = useRef<AbortController | null>(null);
  useEffect(() => {
    const c = new AbortController();
    lifecycle.current = c;
    const abort = () => c.abort();
    signal?.addEventListener('abort', abort, { once: true });
    return () => {
      c.abort();
      signal?.removeEventListener('abort', abort);
    };
  }, [signal]);
  useEffect(() => {
    const c = new AbortController();
    const timer = setTimeout(() => {
      api<{ items: Row[] }>(
        `/library?collection_id=${s.collection_id}&search=${encodeURIComponent(search)}&limit=20`,
        { signal: c.signal },
      )
        .then((p) => {
          if (!c.signal.aborted) setRows(p.items);
        })
        .catch((e) => {
          if (!c.signal.aborted) {
            setError(requestErrorMessage(e));
            onFailure(e);
          }
        });
    }, 200);
    return () => {
      clearTimeout(timer);
      c.abort();
    };
  }, [search, s.collection_id]);
  async function select(id: string) {
    setBusy(true);
    setError('');
    try {
      const item = await api<Item>(`/items/${id}`, { signal: lifecycle.current?.signal });
      if (!lifecycle.current?.signal.aborted) {
        setTarget(item);
        setOrder('');
        setIntentional(false);
      }
    } catch (e) {
      if (!lifecycle.current?.signal.aborted) {
        setError(requestErrorMessage(e));
        onFailure(e);
      }
    } finally {
      if (!lifecycle.current?.signal.aborted) setBusy(false);
    }
  }
  async function decide(dismiss = false) {
    setBusy(true);
    setError('');
    try {
      const result = await api<Item | undefined>(
        `/purchase-suggestions/${s.id}/${dismiss ? 'dismiss' : 'accept'}`,
        {
          method: 'POST',
          signal: lifecycle.current?.signal,
          body: JSON.stringify(
            dismiss
              ? s.revision || 0
              : {
                  item_id: target?.id || createId.current,
                  expected_revision: target?.revision || 0,
                  suggestion_revision: s.revision || 0,
                  title: purchase.title,
                  existing_order_id: order || null,
                  intentional_duplicate: intentional,
                  purchase,
                },
          ),
        },
      );
      if (!lifecycle.current?.signal.aborted) onDone(dismiss ? undefined : result);
    } catch (e) {
      if (!lifecycle.current?.signal.aborted) {
        setError(requestErrorMessage(e));
        onFailure(e);
      }
    } finally {
      if (!lifecycle.current?.signal.aborted) setBusy(false);
    }
  }
  function field(
    key: 'title' | 'platform' | 'edition' | 'format' | 'order_reference',
    label: string,
  ) {
    return (
      <label>
        {label}
        <input
          maxLength={1024}
          value={purchase[key]}
          onChange={(e) => setPurchase((p) => ({ ...p, [key]: e.target.value }))}
        />
      </label>
    );
  }
  return (
    <section className="purchase-review" aria-label="Record purchase">
      <p>{checkReceipt}</p>
      <fieldset disabled={busy}>
        <legend>Purchase details</legend>
        {field('title', 'Title on the receipt')}
        {field('order_reference', 'Order reference')}
        {field('platform', 'Platform')}
        {field('edition', 'Edition')}
        <label>
          Format
          <select
            aria-label="Format"
            value={purchase.format}
            onChange={(e) => setPurchase((p) => ({ ...p, format: e.target.value }))}
          >
            {['unknown', 'physical', 'digital'].map((v) => (
              <option key={v}>{v}</option>
            ))}
          </select>
        </label>
        <label>
          Status
          <select
            aria-label="Status"
            value={purchase.status}
            onChange={(e) =>
              setPurchase((p) => ({ ...p, status: e.target.value as Purchase['status'] }))
            }
          >
            {[
              'unknown',
              'preordered',
              'ordered',
              'purchased',
              'shipped',
              'out_for_delivery',
              'delivered',
              'cancelled',
              'refunded',
            ].map((v) => (
              <option key={v} value={v}>
                {purchaseStatusLabel(v)}
              </option>
            ))}
          </select>
        </label>
        <h3>Record it on</h3>
        <SearchInput
          label={`Find an existing ${noun}`}
          value={search}
          maxLength={256}
          onChange={(e) => setSearch(e.target.value)}
          onClear={() => setSearch('')}
        />
        <div className="purchase-matches">
          {rows.map((row) => (
            <button
              type="button"
              aria-pressed={target?.id === row.id}
              key={row.id}
              onClick={() => void select(row.id)}
            >
              {row.artwork && (
                <img
                  alt=""
                  src={`/api/v1/collections/${row.collection_id}/assets/${row.artwork.id}/thumbnail`}
                />
              )}
              <span>
                {row.title}
                <small>{row.subtitle}</small>
              </span>
            </button>
          ))}
        </div>
        {canCreate && (
          <button
            type="button"
            aria-pressed={!target}
            onClick={() => {
              setTarget(undefined);
              setOrder('');
            }}
          >
            Make a new {noun}
          </button>
        )}
        <p>
          {target ? (
            `Record it on ${target.title}.`
          ) : canCreate ? (
            `A new ${noun} is made with this title.`
          ) : (
            <>
              Choose the {noun} it is for. Not in the collection yet?{' '}
              <button type="button" className="link-button" onClick={() => onAddFiles(purchase)}>
                Add its files
              </button>{' '}
              first, then record it on the new {noun}.
            </>
          )}
        </p>
        {target && (
          <label>
            Order action
            <select
              aria-label="Order action"
              value={order}
              onChange={(e) => {
                setOrder(e.target.value);
                setIntentional(
                  !!target.purchase_orders?.find((o) => o.id === e.target.value)
                    ?.intentional_duplicate,
                );
              }}
            >
              <option value="">Add a separate order</option>
              {(target.purchase_orders || [])
                .filter(
                  (o) =>
                    o.retailer === purchase.retailer &&
                    o.order_reference === purchase.order_reference,
                )
                .map((o) => (
                  <option key={o.id} value={o.id}>
                    Update {o.title}: {purchaseStatusLabel(o.status)}
                  </option>
                ))}
            </select>
          </label>
        )}
        <label>
          <input
            type="checkbox"
            checked={intentional}
            onChange={(e) => setIntentional(e.target.checked)}
          />
          This duplicate purchase is intentional
        </label>
        <p>This records the purchase only. It doesn’t add a physical copy or any files.</p>
        <div className="purchase-actions">
          <button
            className="primary"
            disabled={
              !purchase.title.trim() ||
              purchase.title.startsWith('Unparsed receipt') ||
              purchase.status === 'unknown' ||
              (!target && !canCreate)
            }
            onClick={() => void decide()}
          >
            Save purchase
          </button>
          <button onClick={() => void decide(true)}>Dismiss receipt</button>
          <button onClick={onCancel}>Cancel</button>
        </div>
      </fieldset>
      {error && <p role="alert">{error}</p>}
    </section>
  );
}

function ReceiptSource({ suggestion: s }: { suggestion: Suggestion }) {
  const issue = s.issue
    ? {
        malformed_date: 'The email date is invalid, so the received date is used.',
        unsupported_content: 'The email couldn’t be read.',
        too_large: 'The email is too large.',
        too_many_parts: 'The email has too many parts.',
        unrecognized_layout: 'This receipt format isn’t recognized.',
        incomplete_item_title: 'The full title on this receipt could not be read.',
      }[s.issue]
    : undefined;
  return (
    <>
      {issue && (
        <p className="notice">
          {issue} Check the original email and enter the details, or dismiss it.
        </p>
      )}
      {s.source && (
        <details>
          <summary>Find original email</summary>
          <p>
            Folder: <code>{s.source.folder}</code>
          </p>
          <p>Subject: {s.source.subject || 'Unavailable'}</p>
          <p>Email date: {s.source.date || 'Unavailable'}</p>
          {s.source.message_id && (
            <p>
              Message ID: <code>{s.source.message_id}</code>
            </p>
          )}
          <p>
            IMAP UID {s.source.uid}, UIDVALIDITY {s.source.uid_validity}
          </p>
        </details>
      )}
    </>
  );
}
function RecoveryActions({
  suggestion: s,
  signal,
  onOpen,
  onDone,
  onFailure,
}: {
  suggestion: Suggestion;
  signal?: AbortSignal;
  onOpen: () => void;
  onDone: () => void;
  onFailure: (e: unknown) => void;
}) {
  const [item, setItem] = useState<Item>(),
    [busy, setBusy] = useState(false),
    [error, setError] = useState('');
  const lifecycle = useRef<AbortController | null>(null),
    key = useRef(crypto.randomUUID());
  useEffect(() => {
    const c = new AbortController();
    lifecycle.current = c;
    const abort = () => c.abort();
    signal?.addEventListener('abort', abort, { once: true });
    return () => {
      c.abort();
      signal?.removeEventListener('abort', abort);
    };
  }, [signal]);
  async function open() {
    if (!s.accepted_item) return;
    onOpen();
    setBusy(true);
    setError('');
    try {
      const value = await api<Item>(`/items/${s.accepted_item}`, {
        signal: lifecycle.current?.signal,
      });
      if (!lifecycle.current?.signal.aborted) setItem(value);
    } catch (e) {
      if (!lifecycle.current?.signal.aborted) {
        setError(requestErrorMessage(e));
        onFailure(e);
      }
    } finally {
      if (!lifecycle.current?.signal.aborted) setBusy(false);
    }
  }
  async function apply() {
    setBusy(true);
    setError('');
    try {
      await api(`/purchase-suggestions/${s.id}/${s.accepted_item ? 'reopen' : 'restore'}`, {
        method: 'POST',
        signal: lifecycle.current?.signal,
        headers: { 'Idempotency-Key': key.current },
        body: JSON.stringify(
          s.accepted_item
            ? {
                suggestion_revision: s.revision || 0,
                accepted_item: s.accepted_item,
                expected_item_revision: item?.revision,
              }
            : s.revision || 0,
        ),
      });
      if (!lifecycle.current?.signal.aborted) onDone();
    } catch (e) {
      if (!lifecycle.current?.signal.aborted) {
        setError(requestErrorMessage(e));
        onFailure(e);
      }
    } finally {
      if (!lifecycle.current?.signal.aborted) setBusy(false);
    }
  }
  const count = item?.purchase_orders?.find((o) => o.source_keys.includes(s.id))?.source_keys
    .length;
  return (
    <section aria-label="Undo">
      {!s.accepted_item ? (
        <button disabled={busy} onClick={() => void apply()}>
          Bring back
        </button>
      ) : item ? (
        <>
          <p>
            This removes the purchase from {item.title} and moves {count ?? 'its'}{' '}
            {count === 1 ? 'receipt' : 'receipts'} back to Needs you.
          </p>
          <button disabled={busy} onClick={() => void apply()}>
            Confirm reopen
          </button>
          <button
            disabled={busy}
            onClick={() => {
              setItem(undefined);
              onDone();
            }}
          >
            Keep it recorded
          </button>
        </>
      ) : (
        <button disabled={busy} onClick={() => void open()}>
          Reopen receipt
        </button>
      )}
      {busy && <p role="status">Updating…</p>}
      {error && <p role="alert">{error}</p>}
    </section>
  );
}
