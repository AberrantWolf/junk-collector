import React, {
  useEffect,
  useRef,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
  collectionType,
  type EntryPartProps,
} from '../shared/runtime';
import type { components } from '../generated/api';
import ActionMenu from '../shared/action-menu';
import { LazyManagement } from '@collector/runtime';
import {
  actsHere,
  entryFixContext,
  problemFix,
  type EntryPlace,
  type ProblemFix,
  type FixContext,
} from './entry-problems';
import ProblemStrip, { reachSection } from '../review/problem-strip';
import { requestTrackEditing } from './music-tracks';
import { Artwork, entryMenuItems, type EntryActions } from './entry-parts';
import type { EntryTab, EntryTabProps } from './entry-tab';
import EntryOverview from './entry-overview';
import EntryIdentity from './entry-identity';
import EntryCopies from './entry-copies';
import EntryFiles from './entry-files';
import EntryAttachments from './entry-attachments';
import ReviewQueueBar from '../review/review-queue-bar';

// One full-width page per entry, five tabs: the one place to fix an entry,
// whether it was opened from Review or the Library. Curator parts load
// from curation.js (served only where curation is allowed), so viewers never
// download them. The entry page owner is expected to rework each tab.

type Item = components['schemas']['PresentedItem'];
type CollectionType = components['schemas']['ModuleDescriptor'];
export type { EntryTab } from './entry-tab';
const entryTabs: EntryTab[] = ['overview', 'identity', 'copies', 'files', 'attachments'];
const tabLabels: Record<EntryTab, string> = {
  overview: 'Overview',
  identity: 'Identity',
  copies: 'Copies',
  files: 'Files',
  attachments: 'Attachments',
};

export type Props = {
  // The menu's actions for the loaded entry.
  actions: (item: Item) => EntryActions;
  onOpenEntry: (item: string) => void;
  onOpenCredit?: (collection: string, role: string, personKey: string) => void;
  itemId: string;
  tab: string;
  from: string;
  userId: string;
  curation: boolean;
  refresh: number;
  collectionTypes: CollectionType[];
  // `replace` corrects the address without adding a history entry.
  onTab: (tab: EntryTab, replace?: boolean) => void;
  onBack: () => void;
  // The entry belongs to this collection; the shell selects it.
  onCollection: (collection: string) => void;
  onLoaded: (item: Item) => void;
  onChanged: () => void;
  onSessionExpired: () => void;
  onAddPartToList: (item: Item, source?: string, track?: number) => void;
  // Queue mode (see review-queue.ts): the queue this page is a step of, or
  // empty. The shell passes it only to people who curate, since Review is
  // theirs. `onQueueStep` opens another step; `onQueueLeave` stays here
  // without the queue. In queue mode `onBack` returns to Review as it was.
  queue: string;
  onQueueStep: (item: string, queue: string) => void;
  onQueueLeave: () => void;
  // For the problem strip: a Settings section of a collection, and one
  // import's page in Activity (`work` is its work link, such as import:<id>).
  canAdminister: boolean;
  onOpenSettings: (section: string, collection: string) => void;
  onOpenWork: (work: string) => void;
  // Where to bring into view once the entry shows: the section where the
  // Review row it was opened from gets fixed (see openingPlace). Used once.
  reach?: EntryPlace;
};

function loadError(error: unknown) {
  if (isApiRequestError(error) && error.status === 400)
    return 'This address does not point to an entry.';
  if (isApiRequestError(error) && [403, 404].includes(error.status))
    return 'This entry is unavailable or you no longer have access.';
  return requestErrorMessage(error);
}

export default function EntryPage(props: Props) {
  const {
    itemId,
    tab,
    from,
    userId,
    curation,
    refresh,
    collectionTypes,
    onTab,
    onBack,
    onCollection,
    onLoaded,
    onChanged,
    onSessionExpired,
    onAddPartToList,
  } = props;
  const [item, setItem] = useState<Item>();
  const [error, setError] = useState('');
  const [retry, setRetry] = useState(0);
  const [retryable, setRetryable] = useState(true);
  // A failed reload keeps showing the loaded entry (and any half-typed form)
  // with a notice; only a first load that fails shows the error alone.
  useEffect(() => {
    const controller = new AbortController();
    setError('');
    api<Item>(`/items/${encodeURIComponent(itemId)}`, { signal: controller.signal })
      .then((value) => {
        if (!controller.signal.aborted) {
          setItem(value);
          onLoaded(value);
        }
      })
      .catch((e) => {
        if (controller.signal.aborted) return;
        if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
        else {
          setError(loadError(e));
          setRetryable(!(isApiRequestError(e) && e.status === 400));
        }
      });
    return () => controller.abort();
  }, [itemId, refresh, retry]);
  const heading = useRef<HTMLHeadingElement>(null);
  const loaded = item?.id === itemId;
  const tabBar = useRef<HTMLElement>(null);
  // On a narrow screen the tabs scroll sideways; the bar marks which edges
  // hide more tabs so CSS can fade them as a cue.
  useEffect(() => {
    const bar = tabBar.current;
    if (!bar) return;
    const mark = () => {
      bar.dataset.moreBefore = String(bar.scrollLeft > 1);
      bar.dataset.moreAfter = String(bar.scrollLeft + bar.clientWidth < bar.scrollWidth - 1);
    };
    const chosen = bar.querySelector<HTMLElement>('[aria-current="page"]');
    if (
      chosen &&
      (chosen.offsetLeft < bar.scrollLeft ||
        chosen.offsetLeft + chosen.offsetWidth > bar.scrollLeft + bar.clientWidth)
    )
      bar.scrollLeft = chosen.offsetLeft - 16;
    mark();
    bar.addEventListener('scroll', mark, { passive: true });
    window.addEventListener('resize', mark);
    return () => {
      bar.removeEventListener('scroll', mark);
      window.removeEventListener('resize', mark);
    };
  }, [loaded, tab]);
  useEffect(() => {
    if (loaded) heading.current?.focus({ preventScroll: true });
  }, [loaded]);
  useEffect(() => {
    if (loaded && item) onCollection(item.collection_id);
  }, [loaded, item?.collection_id]);
  useEffect(() => {
    document.title = loaded && item ? `${item.title} · Junk Collector` : 'Junk Collector';
  }, [loaded, item?.title]);
  const type = collectionType(loaded ? item!.domain.module : undefined);
  const canEdit = !!item && curation && item.content_permissions.can_edit && !item.deleted;
  // Someone who can't edit sees Overview, a read-only Files tab (downloads
  // and recorded checks) and Attachments.
  const tabs: EntryTab[] = canEdit ? entryTabs : ['overview', 'files', 'attachments'];
  const current: EntryTab = tabs.includes(tab as EntryTab) ? (tab as EntryTab) : 'overview';
  useEffect(() => {
    if (loaded && tab && tab !== current) onTab(current, true);
  }, [loaded, tab, current]);
  // A problem strip button that leads to another tab: once that tab shows,
  // look for the place each frame (its parts load lazily) and stop when it is
  // reached or after a few seconds.
  const [pending, setPending] = useState<{ tab: EntryTab; reach: () => boolean; until: number }>();
  // A fix the strip made changes what the shown tab read (Identity lists the
  // same reasons); the tab reads again, unless it holds unsaved changes.
  const [tabReads, setTabReads] = useState(0);
  useEffect(() => {
    if (!pending || current !== pending.tab) return;
    let frame = 0;
    const { until } = pending;
    const step = () => {
      if (pending.reach() || Date.now() > until) {
        setPending(undefined);
        return;
      }
      frame = requestAnimationFrame(step);
    };
    step();
    return () => cancelAnimationFrame(frame);
  }, [pending, current]);
  // Opened from a Review row: go to the section where its reason is fixed,
  // once, on the tab the address already names.
  const arrival = useRef(props.reach);
  // `tracks` turns on Edit tracks instead, as the strip's button does.
  useEffect(() => {
    const place = arrival.current;
    if (!loaded || !(place?.section || place?.tracks)) return;
    arrival.current = undefined;
    const { section, fallback } = place;
    const id = item!.id;
    setPending({
      tab: place.tab,
      reach: place.tracks ? () => requestTrackEditing(id) : () => reachSection(section!, fallback),
      until: Date.now() + 8000,
    });
  }, [loaded]);
  const back = (
    <nav className="entry-return" aria-label="Entry navigation">
      <button type="button" onClick={onBack}>
        ‹ {from === 'review' ? 'Review' : 'Library'}
      </button>
      {from === 'review' && props.queue && (
        <ReviewQueueBar
          itemId={itemId}
          queue={props.queue}
          revision={`${refresh}/${loaded ? `${item!.revision}/${item!.updated_at}` : ''}`}
          onStep={props.onQueueStep}
          onReturn={onBack}
          onLeave={props.onQueueLeave}
          onSessionExpired={onSessionExpired}
        />
      )}
    </nav>
  );
  // An address that names no entry cannot succeed on retry.
  const notice = error && (
    <div role="alert" className="notice error">
      {error}
      {retryable && (
        <>
          {' '}
          <button type="button" onClick={() => setRetry((v) => v + 1)}>
            Retry
          </button>
        </>
      )}
    </div>
  );
  if (!loaded)
    return (
      <>
        {back}
        {notice || <p role="status">Loading entry…</p>}
      </>
    );
  const entry = item!;
  const actions = props.actions(entry);
  const listEditing = curation && entry.effective_permissions.can_curate && !entry.deleted;
  const changed = (next: Item) => {
    setItem(next);
    onChanged();
  };
  const fixed = (next: Item) => {
    changed(next);
    if (!document.querySelector('.entry-tab [data-unsaved="true"]')) setTabReads((v) => v + 1);
  };
  const editor = (section: string) => (
    <LazyManagement
      key={`${entry.id}/${section}`}
      name="curation"
      props={{
        section,
        item: entry,
        collectionTypes,
        onSaved: (saved: Item) => {
          if (saved.id === entry.id) changed(saved);
          else props.onOpenEntry(saved.id);
        },
        onSessionExpired,
      }}
    />
  );
  const openCredit = props.onOpenCredit
    ? (role: string, personKey: string) => props.onOpenCredit!(entry.collection_id, role, personKey)
    : undefined;
  const partProps: EntryPartProps = {
    item: entry,
    canEdit,
    onAddToList: listEditing ? (source, track) => onAddPartToList(entry, source, track) : undefined,
    onOpenCredit: openCredit,
    onOpenFiles: () => onTab('files'),
    openWayOut: (action) => {
      const fix = problemFix({}, action, fixContext);
      return fix && !actsHere(fix) && fix.kind !== 'remove' ? () => go(fix) : undefined;
    },
    onOpenActivity: actions.onActivity,
    onChanged: changed,
    onSessionExpired,
    editor,
  };
  const facts = type.components.facts?.(entry) ?? [entry.subtitle].filter(Boolean);
  // Extra formats are on the Files tab, the same place the strip leads to.
  const menu = entryMenuItems(entry, curation, {
    ...actions,
    onOpenEntry: props.onOpenEntry,
    onExtraFormats: () => go({ kind: 'place', tab: 'files', section: 'entry-extra-formats' }),
  });
  const { HeaderActions } = type.components;
  const fixContext: FixContext = entryFixContext(entry, type, props.canAdminister);
  function go(fix: ProblemFix) {
    if (fix.kind === 'remove') actions.onRemove();
    else if (fix.kind === 'work') props.onOpenWork(fix.work);
    else if (fix.kind === 'settings') props.onOpenSettings(fix.section, entry.collection_id);
    else if (fix.kind === 'tracks') {
      setPending({
        tab: 'overview',
        reach: () => requestTrackEditing(entry.id),
        until: Date.now() + 8000,
      });
      if (current !== 'overview') onTab('overview');
    } else if (fix.kind === 'place') {
      setPending({
        tab: fix.tab,
        reach: () => reachSection(fix.section, fix.fallback),
        until: Date.now() + 8000,
      });
      if (current !== fix.tab) onTab(fix.tab);
    }
  }
  const tabProps: EntryTabProps = {
    entry,
    type,
    partProps,
    userId,
    canEdit,
    refresh,
    editor,
    onTab: (value) => onTab(value),
    onChanged: changed,
    onOpenEntry: props.onOpenEntry,
    onOpenCredit: openCredit,
    onSessionExpired,
  };
  return (
    <article className="entry-page" aria-labelledby="entry-title">
      {back}
      {notice}
      <header className="entry-header">
        <Artwork item={entry} retryable />
        <div className="entry-heading">
          <h1 id="entry-title" ref={heading} tabIndex={-1}>
            {entry.title}
          </h1>
          {facts.length > 0 && <p className="entry-facts">{facts.join(' · ')}</p>}
        </div>
        <div className="entry-actions">
          {HeaderActions && <HeaderActions {...partProps} />}
          {menu.length > 0 && <ActionMenu label={`${entry.title} actions`}>{menu}</ActionMenu>}
        </div>
      </header>
      <ProblemStrip
        item={entry}
        curation={canEdit}
        context={fixContext}
        onGo={go}
        onChanged={fixed}
        onSessionExpired={onSessionExpired}
      />
      {/* Tab and section changes replace the history entry, so Back leaves the page instead of stepping through tabs. */}
      <nav ref={tabBar} className="entry-tabs" aria-label={`${entry.title} sections`}>
        {tabs.map((value) => (
          <button
            key={value}
            type="button"
            aria-current={value === current ? 'page' : undefined}
            onClick={() => {
              setPending(undefined);
              onTab(value);
            }}
          >
            {tabLabels[value]}
          </button>
        ))}
      </nav>
      <section key={tabReads} className="entry-tab" aria-label={tabLabels[current]}>
        {current === 'overview' && <EntryOverview {...tabProps} />}
        {current === 'identity' && <EntryIdentity {...tabProps} />}
        {current === 'copies' && <EntryCopies {...tabProps} />}
        {current === 'files' && <EntryFiles {...tabProps} />}
        {current === 'attachments' && <EntryAttachments {...tabProps} />}
      </section>
    </article>
  );
}
