import { initializeAppearance } from '../settings/appearance';
import { SearchInput } from '../shared/search-input';
import {
  pendingDigitalSubmissions,
  recoverDigitalSubmissions,
  submitDigitalAlbum,
  dismissDigitalSubmission,
  type DigitalSubmission,
} from '../player/digital-submissions';
import React, {
  useEffect,
  useRef,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
  setRecentAuthenticationHandler,
  setApiIdentity,
  useOperationScope,
  collectionType,
  collectionTypeOf,
  setTypeDescriptors,
  knownCollectionTypes,
  searchPlaceholder,
} from '../shared/runtime';
import { createRoot } from 'react-dom/client';
import type { components } from '../generated/api';
import PairDevice from '../settings/pair-device';
import { RecoveryCodesPrompt } from '../settings/settings-you';
import MediaDock from '../player/media-dock';
import '../player/music-player';
import CollectionLists from '../library/collection-lists';
import CollectionListChooser from '../library/collection-list-chooser';
import LazyManagement from '../shared/lazy-management';
import { setMusicQueueUser } from '../player/music-queue';
import { decodeQueue, queueReturn } from '../review/review-queue';
import {
  useBrowseNavigation,
  signOutConfirmed,
  placeOf,
  type BrowseLocation,
} from './browse-navigation';
import { moveOldLinks } from './work-navigation';
import {
  idleRead,
  readsSelected,
  selectedRead,
  showsReadFailure,
  type SelectedRead,
  type SelectedReadEvent,
} from '../shared/selected-collection-model';
import '../entry/type-overview-parts';
import '../entry/type-files-parts';
import '../settings/type-settings-parts';
import EntryPage, { type EntryTab } from '../entry/entry-page';
import LibraryPage, { resetLibraryCache } from '../library/library-page';
import SettingsPage from '../settings/settings-page';
import Sidebar from './sidebar';
import UploadBar from '../imports/upload-bar';
import { useRunningWork } from './running-work';
import { Login, RecentAuthentication } from './sign-in';
import { afterDeleting } from '../entry/deletion-notice';
import type { EntryActions } from '../entry/entry-parts';
import type { EntryPlace } from '../entry/entry-problems';

// The router. It owns the session, the collection list and the sidebar, and
// mounts one page for the address: Library, Lists, Add, Review, Extra
// formats, Activity, an entry's page or Settings. Pages own their contents;
// browse-navigation.ts owns the addresses. Owned by the navigation shell.

// app.js is the shared runtime for every lazily loaded file (they import
// '@collector/runtime', which build.mjs points here).
export * from '../shared/runtime';
export { default } from '../shared/runtime';

type Collection = components['schemas']['PresentedCollection'];
type CollectionPageState = {
  key: string;
  items: Collection[];
  cursor: string | null;
  ready: boolean;
  loading: boolean;
  error: string;
};
type Features = components['schemas']['FeaturesResponse'];
type Item = components['schemas']['PresentedItem'];
// What "Add to list" needs to know about an entry; a Library row has it too.
type ListTarget = { id: string; collection_id: string; title: string; module: string };
const listTarget = (item: Item): ListTarget => ({
  id: item.id,
  collection_id: item.collection_id,
  title: item.title,
  module: item.domain.module,
});
type Principal = components['schemas']['Principal'];
type Account = components['schemas']['AccountView'];
type CollectionType = components['schemas']['ModuleDescriptor'];
type ReviewCounts = { needs_you: number; nice_to_haves: number; setup: number };

const pageTitles: Record<Exclude<BrowseLocation['page'], 'entry'>, string> = {
  library: 'Library',
  lists: 'Lists',
  imports: 'Add',
  metadata: 'Review',
  preparation: 'Extra formats',
  activity: 'Activity',
  settings: 'Settings',
};
// Pages only curators use, with the sentence a viewer sees there instead.
const curatorPages: Partial<Record<BrowseLocation['page'], string>> = {
  imports: 'Adding to a collection',
  metadata: 'Review',
  preparation: 'Making extra formats',
  activity: 'Activity',
};

function App() {
  const navigation = useBrowseNavigation();
  const { route, navigate } = navigation;
  const { collection, search } = route;
  const [menuOpen, setMenuOpen] = useState(false);
  const [entryItem, setEntryItem] = useState<Item>();
  const [libraryCount, setLibraryCount] = useState('');
  const [listAddition, setListAddition] = useState<{
    item: ListTarget;
    source?: string;
    track?: number;
    audio?: boolean;
  }>();
  const [removal, setRemoval] = useState<Item>();
  useEffect(() => setListAddition(undefined), [route.page, route.collection, route.item]);
  const [recovered, setRecovered] = useState(false);
  const [features, setFeatures] = useState<Features>();
  const [actor, setActorState] = useState<Principal>();
  const [ready, setReady] = useState(false);
  const [collectionPage, setCollectionPage] = useState<CollectionPageState>({
    key: '',
    items: [],
    cursor: null,
    ready: false,
    loading: true,
    error: '',
  });
  const [collectionSearch, setCollectionSearch] = useState('');
  const [collectionRevision, setCollectionRevision] = useState(0);
  const [selectedCollectionExact, setSelectedCollectionExact] = useState<Collection>();
  const [collectionUnavailable, setCollectionUnavailable] = useState(false);
  const [selectedReadState, setSelectedReadState] = useState<SelectedRead>(idleRead);
  const [collectionTypes, setCollectionTypes] = useState<CollectionType[]>([]);
  const [error, setError] = useState('');
  const [loginMessage, setLoginMessage] = useState('');
  const [notice, setNotice] = useState('');
  const [refresh, setRefresh] = useState(0);
  const [digitalAdmissions, setDigitalAdmissions] = useState<DigitalSubmission[]>([]);
  useEffect(() => {
    const user = actor?.user_id;
    const update = () => setDigitalAdmissions(user ? pendingDigitalSubmissions(user) : []);
    update();
    if (user) recoverDigitalSubmissions(user);
    window.addEventListener('collector-digital-submission', update);
    return () => window.removeEventListener('collector-digital-submission', update);
  }, [actor?.user_id]);
  const [account, setAccount] = useState<Account>();
  const [access, setAccess] = useState<{ ready: boolean; curate: boolean; manage: boolean }>({
    ready: false,
    curate: false,
    manage: false,
  });
  const collectionKey = JSON.stringify([actor?.user_id, collectionSearch, collectionRevision]);
  const collectionReads = useOperationScope(collectionKey);
  const collectionCurrent = collectionPage.key === collectionKey;
  const collections = collectionCurrent ? collectionPage.items : [];
  const collectionCursor = collectionCurrent ? collectionPage.cursor : null;
  const collectionsReady = collectionCurrent && collectionPage.ready;
  const collectionLoading = !collectionCurrent || collectionPage.loading;
  const collectionError = collectionCurrent ? collectionPage.error : '';
  useEffect(() => {
    setMusicQueueUser(actor?.user_id);
    return () => setMusicQueueUser(undefined);
  }, [actor?.user_id]);
  function setActor(value?: Principal) {
    setApiIdentity(value);
    setActorState(value);
  }
  function adoptAccount(next: Account) {
    setAccount((current) =>
      current?.id === next.id && current.revision > next.revision ? current : next,
    );
  }
  useEffect(() => {
    const userId = actor?.user_id;
    if (!userId || location.pathname === '/pair') return;
    const controller = new AbortController();
    api<Account>('/me/profile', { signal: controller.signal, operation: 'Load signed-in account' })
      .then((next) => {
        if (!controller.signal.aborted && next.id === userId) adoptAccount(next);
      })
      .catch((error) => {
        if (
          !controller.signal.aborted &&
          isApiRequestError(error) &&
          error.code === 'unauthenticated'
        )
          handleFailure(error);
      });
    return () => controller.abort();
  }, [actor?.user_id]);
  // Recent sign-in: a server action that needs a fresh password asks here,
  // over whatever page is open, and the action continues afterwards.
  const [reauth, setReauth] = useState<number | null>(null);
  const reauthGeneration = useRef(0);
  const [reauthUsername, setReauthUsername] = useState('');
  const reauthSettlement = useRef<{
    id: number;
    userId: string;
    resolve: (identity: Principal) => void;
    reject: (error: Error) => void;
  } | null>(null);
  useEffect(() => {
    setRecentAuthenticationHandler(async ({ identity, signal }) => {
      const id = ++reauthGeneration.current;
      const profile = await api<{ username: string }>('/me/profile', { signal });
      signal.throwIfAborted();
      if (id !== reauthGeneration.current) throw new Error('Sign-in cancelled.');
      setReauthUsername(profile.username);
      return new Promise<Principal>((resolve, reject) => {
        const abort = () => finishReauth(undefined, id);
        signal.addEventListener('abort', abort, { once: true });
        reauthSettlement.current = {
          id,
          userId: identity.user_id,
          resolve: (value) => {
            signal.removeEventListener('abort', abort);
            if (value.user_id !== identity.user_id)
              reject(new Error('Account changed. Check the pending action.'));
            else resolve(value);
          },
          reject: (error) => {
            signal.removeEventListener('abort', abort);
            reject(error);
          },
        };
        setReauth(id);
      });
    });
    return () => setRecentAuthenticationHandler();
  }, []);
  function finishReauth(value: Principal | undefined, id: number) {
    const settlement = reauthSettlement.current;
    if (settlement?.id !== id) return;
    reauthSettlement.current = null;
    reauthGeneration.current++;
    setReauth(null);
    if (value) {
      if (value.user_id !== settlement.userId) {
        settlement.reject(new Error('Account changed. The pending action was not submitted.'));
        clearSession('You are signed in as a different account. Sign in again.');
        return;
      }
      setActor(value);
      settlement.resolve(value);
    } else settlement.reject(new Error('Sign-in cancelled. Your changes are still here.'));
  }
  const curatorReady = !!features?.curation && access.curate;
  // The sidebar badge counts entries that need the curator. Only the Review
  // page polls quickly; elsewhere a slow refresh is enough.
  const [reviewCounts, setReviewCounts] = useState<ReviewCounts>();
  useEffect(() => {
    if (!curatorReady || !actor) return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    async function load() {
      try {
        const value = await api<ReviewCounts>(
          `/review/counts${collection ? '?collection_id=' + collection : ''}`,
          { signal: controller.signal },
        );
        if (!controller.signal.aborted) setReviewCounts(value);
      } catch {
        /* The badge is optional; pages report their own errors. */
      }
      if (!controller.signal.aborted) timer = setTimeout(() => void load(), 30000);
    }
    void load();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [curatorReady, actor?.user_id, collection, refresh]);
  const running = useRunningWork({
    enabled: !!actor && curatorReady,
    collection,
    refresh,
    onSessionExpired: () => clearSession('Your session ended. Sign in again.'),
  });

  function clearSession(message: string) {
    if (location.pathname !== '/pair') navigation.reset();
    setApiIdentity(undefined);
    if (reauthSettlement.current) finishReauth(undefined, reauthSettlement.current.id);
    else reauthGeneration.current++;
    setMusicQueueUser(undefined);
    setAccount(undefined);
    collectionReads.cancel();
    resetLibraryCache();
    setCollectionPage({ key: '', items: [], cursor: null, ready: false, loading: true, error: '' });
    setSelectedCollectionExact(undefined);
    setCollectionUnavailable(false);
    setAccess({ ready: false, curate: false, manage: false });
    setCollectionTypes([]);
    setError('');
    setNotice('');
    setLoginMessage(message);
    setActor(undefined);
  }
  function handleFailure(value: unknown, forbiddenMessage?: string) {
    if (isApiRequestError(value) && value.code === 'unauthenticated') {
      clearSession('Your session ended. Sign in again; the last change was not saved.');
      return;
    }
    setError(requestErrorMessage(value, forbiddenMessage));
  }

  useEffect(() => {
    api<Features>('/features')
      .then(setFeatures)
      .catch((e) => setError(requestErrorMessage(e)));
    const recoveredUser = history.state?.recoveredUser;
    const refreshedSessionDocument = history.state?.refreshedSessionDocument;
    if (recoveredUser || refreshedSessionDocument) {
      const state = { ...history.state };
      delete state.recoveredUser;
      delete state.refreshedSessionDocument;
      history.replaceState(state, '');
    }
    api<Principal>('/me')
      .then((value) => {
        // Cross-site navigation can omit the Strict cookie even when same-origin API calls have it.
        if (
          !refreshedSessionDocument &&
          !document.querySelector('meta[name="collector-session"]')
        ) {
          history.replaceState(
            { ...history.state, recoveredUser, refreshedSessionDocument: true },
            '',
          );
          location.replace(location.href);
          return;
        }
        setRecovered(recoveredUser === value.user_id);
        setActor(value);
        setLoginMessage('');
        setReady(true);
      })
      .catch((e) => {
        if (!isApiRequestError(e) || e.code !== 'unauthenticated') setError(requestErrorMessage(e));
        setReady(true);
      });
  }, []);
  useEffect(() => {
    if (!actor) return;
    collectionReads.cancel();
    setCollectionPage((state) =>
      state.key === collectionKey
        ? { ...state, loading: true, error: '' }
        : { key: collectionKey, items: [], cursor: null, ready: false, loading: true, error: '' },
    );
    const timer = setTimeout(() => {
      const query = new URLSearchParams({ search: collectionSearch, limit: '50' });
      void collectionReads.run(
        (attempt) =>
          api<{ items: Collection[]; next_cursor: string | null }>(`/collection-search?${query}`, {
            signal: attempt.signal,
          }),
        {
          success: (page) =>
            setCollectionPage({
              key: collectionKey,
              items: page.items,
              cursor: page.next_cursor,
              ready: true,
              loading: false,
              error: '',
            }),
          failure: (e) => {
            setCollectionPage((state) =>
              state.key === collectionKey ? { ...state, error: requestErrorMessage(e) } : state,
            );
            if (isApiRequestError(e) && e.code === 'unauthenticated') handleFailure(e);
          },
          settled: () =>
            setCollectionPage((state) =>
              state.key === collectionKey ? { ...state, loading: false } : state,
            ),
        },
      );
    }, 150);
    return () => clearTimeout(timer);
  }, [collectionKey, refresh]);
  useEffect(() => {
    if (!actor) return;
    const controller = new AbortController();
    Promise.all([
      api<{ items: Collection[] }>(`/collection-search?limit=1&min_role=1`, {
        signal: controller.signal,
        operation: 'Load curation access',
      }),
      api<{ items: Collection[] }>(`/collection-search?limit=1&min_role=2`, {
        signal: controller.signal,
        operation: 'Load collection management access',
      }),
    ])
      .then(([curators, owners]) => {
        if (!controller.signal.aborted)
          setAccess({
            ready: true,
            curate: curators.items.length > 0,
            manage: owners.items.length > 0,
          });
      })
      .catch((e) => {
        if (!controller.signal.aborted) {
          setAccess((current) => ({ ...current, ready: true }));
          handleFailure(e);
        }
      });
    return () => controller.abort();
  }, [actor, refresh]);
  // The collection the address names. One that cannot be read (removed, or
  // access lost) is dropped from the address with a notice, so no page waits
  // for it. The first page of the collection list is checked first; once the
  // list has answered, or failed, the collection is read on its own. Any other
  // failure is kept with a Retry (selected-collection-model.ts).
  const listSettled = collectionsReady || !!collectionError;
  const retrySelected = () =>
    setSelectedReadState((state) => selectedRead(state, { kind: 'retry' }));
  useEffect(() => {
    const read = (event: SelectedReadEvent) =>
      setSelectedReadState((state) => selectedRead(state, event));
    if (!actor || !collection) {
      setSelectedCollectionExact(undefined);
      read({ kind: 'reset' });
      return;
    }
    const known = collections.find((value) => value.id === collection);
    if (known) {
      setSelectedCollectionExact(known);
      setCollectionUnavailable(false);
      read({ kind: 'found' });
      return;
    }
    if (!readsSelected({ collection, known: false, listSettled })) return;
    const controller = new AbortController();
    read({ kind: 'start' });
    api<Collection>(`/collections/${encodeURIComponent(collection)}`, { signal: controller.signal })
      .then((value) => {
        if (!controller.signal.aborted) {
          setSelectedCollectionExact(value);
          setCollectionUnavailable(false);
          read({ kind: 'found' });
        }
      })
      .catch((e) => {
        if (controller.signal.aborted) return;
        if (isApiRequestError(e) && [400, 403, 404].includes(e.status)) {
          read({ kind: 'reset' });
          setCollectionUnavailable(true);
          navigate({ collection: '', item: route.page === 'entry' ? route.item : '' }, true);
        } else if (isApiRequestError(e) && e.code === 'unauthenticated') handleFailure(e);
        else read({ kind: 'failed', error: requestErrorMessage(e) });
      });
    return () => controller.abort();
  }, [actor, collection, collections, listSettled, selectedReadState.attempt]);
  async function moreCollections() {
    if (!collectionCurrent || !collectionCursor || collectionLoading) return;
    setCollectionPage((state) =>
      state.key === collectionKey ? { ...state, loading: true, error: '' } : state,
    );
    const query = new URLSearchParams({
      search: collectionSearch,
      limit: '50',
      cursor: collectionCursor,
    });
    await collectionReads.run(
      (attempt) =>
        api<{ items: Collection[]; next_cursor: string | null }>(`/collection-search?${query}`, {
          signal: attempt.signal,
        }),
      {
        success: (page) =>
          setCollectionPage((state) =>
            state.key === collectionKey
              ? {
                  ...state,
                  items: [
                    ...state.items,
                    ...page.items.filter(
                      (value) => !state.items.some((previous) => previous.id === value.id),
                    ),
                  ],
                  cursor: page.next_cursor,
                }
              : state,
          ),
        failure: (e) => {
          setCollectionPage((state) =>
            state.key === collectionKey ? { ...state, error: requestErrorMessage(e) } : state,
          );
          if (isApiRequestError(e) && e.code === 'unauthenticated') handleFailure(e);
        },
        settled: () =>
          setCollectionPage((state) =>
            state.key === collectionKey ? { ...state, loading: false } : state,
          ),
      },
    );
  }
  useEffect(() => {
    let active = true;
    if (actor)
      api<CollectionType[]>('/collection-types')
        .then((value) => {
          if (active) {
            setTypeDescriptors(value);
            setCollectionTypes(value);
          }
        })
        .catch((e) => {
          if (active) handleFailure(e);
        });
    return () => {
      active = false;
    };
  }, [actor]);
  // The tab title names the page; the sign-in form is just the product.
  useEffect(() => {
    if (!actor) document.title = 'Junk Collector';
    else if (route.page !== 'entry') document.title = `${pageTitles[route.page]} · Junk Collector`;
  }, [route.page, !!actor]);

  // Choosing a collection in the sidebar. An entry page shows one entry, so
  // it gives way to that collection's Library; a type's own Settings section
  // gives way to General unless the new collection is the same type.
  function chooseCollection(id: string) {
    if (id === collection) return;
    setCollectionUnavailable(false);
    const next = collections.find((value) => value.id === id);
    const keepSection =
      !!next &&
      !!selectedCollection &&
      collectionTypeOf(next).key === collectionTypeOf(selectedCollection).key;
    navigate({
      collection: id,
      item: '',
      batch: '',
      group: '',
      list: '',
      ...(route.page === 'entry' ? { page: 'library' } : {}),
      ...(route.page === 'settings' && route.section.includes('/') && !keepSection
        ? { section: 'general' }
        : {}),
    });
  }
  function goToPlace(place: ReturnType<typeof placeOf>) {
    if (place === 'settings') navigate({ page: 'settings', section: '' });
    else navigate({ page: place, item: '', batch: '', group: '' });
  }
  async function changeItemVisibility(item: Item, removed: boolean) {
    try {
      await api<Item>(`/items/${item.id}/${removed ? 'remove' : 'restore'}`, {
        method: 'POST',
        body: JSON.stringify({ expected_revision: item.revision }),
      });
      setNotice(removed ? 'Entry removed.' : 'Entry restored.');
      // The Library page before this one lists removed entries, which this
      // one no longer is; "‹ Library" goes to all entries with it open instead.
      if (!removed && route.page === 'entry' && route.item === item.id)
        navigation.returnInstead('library', { filter: 'all', search: '', item: item.id });
      setRefresh((value) => value + 1);
    } catch (error) {
      handleFailure(error, 'You no longer have permission to change this entry.');
    }
  }
  // `reach`: a section the entry page brings into view once it shows (where
  // a Review row's reason is fixed). Kept for that one opening only.
  const arrival = useRef<{ item: string; place: EntryPlace } | undefined>(undefined);
  function openEntry(
    item: string,
    tab: EntryTab = 'overview',
    itemCollection?: string,
    from = '',
    queue = '',
    reach?: EntryPlace,
  ) {
    if (
      navigate({
        page: 'entry',
        item,
        tab,
        from,
        queue,
        ...(itemCollection && collection && itemCollection !== collection
          ? { collection: itemCollection }
          : {}),
      })
    )
      arrival.current = reach?.section || reach?.tracks ? { item, place: reach } : undefined;
  }
  // An import's page in Activity (`work` is its work link, such as import:<id>).
  function openWork(work: string, item = '') {
    if (!navigate({ page: 'activity', item })) return;
    const url = new URL(location.href);
    url.searchParams.set('work', work);
    history.replaceState(history.state, '', url);
  }
  function openSettings(section = '') {
    setMenuOpen(false);
    navigate({ page: 'settings', section });
  }
  // The phone menu closes whenever the page changes, however it changed (a
  // link inside the menu, Back, a control on the page).
  useEffect(() => setMenuOpen(false), [navigation.revision]);
  // Older parts still announce where to go with window events.
  useEffect(() => {
    const open = (event: Event) => {
      const detail = (event as CustomEvent<{ collection: string; attach: string }>).detail;
      navigate({ page: 'imports', collection: detail.collection, item: '', attach: detail.attach });
    };
    window.addEventListener('collector-open-imports', open);
    return () => window.removeEventListener('collector-open-imports', open);
  }, [route]);
  useEffect(() => {
    const open = (event: Event) => {
      const detail = (event as CustomEvent<{ item: string; collection: string }>).detail;
      openEntry(detail.item, 'overview', detail.collection);
    };
    window.addEventListener('collector-open-entry', open);
    return () => window.removeEventListener('collector-open-entry', open);
  }, [route]);
  useEffect(() => {
    const open = () =>
      navigate({ page: 'activity', item: route.page === 'entry' ? route.item : '' });
    window.addEventListener('collector-open-work', open);
    return () => window.removeEventListener('collector-open-work', open);
  }, [route]);
  async function signOut() {
    if (!signOutConfirmed()) return;
    // The next person to sign in starts at the Library, not on this one's page.
    const leave = () => {
      if (location.pathname !== '/pair') history.replaceState(null, '', '/');
      clearSession('');
    };
    try {
      await api('/auth/logout', { method: 'POST' });
      leave();
    } catch (e) {
      if (isApiRequestError(e) && e.code === 'unauthenticated') leave();
      else handleFailure(e);
    }
  }

  if (!ready) return <div className="loading">Opening your collection…</div>;
  if (!actor)
    return (
      <Login
        features={features}
        error={loginMessage || error}
        onLogin={(value, recovery) => {
          if (recovery)
            history.replaceState({ ...history.state, recoveredUser: value.user_id }, '');
          // Load the document with the session cookie so its playback policy can include trusted origins.
          location.reload();
        }}
      />
    );
  const reauthDialog = reauth !== null && (
    <RecentAuthentication
      key={reauth}
      username={reauthUsername}
      passkeys={!!features?.passkeys}
      onAuthenticated={(value) => finishReauth(value, reauth)}
      onCancel={() => finishReauth(undefined, reauth)}
    />
  );
  if (location.pathname === '/pair')
    return (
      <>
        <PairDevice
          key={actor.user_id}
          onSignOut={() => void signOut()}
          onSessionExpired={() => clearSession('Sign in again to approve this app.')}
        />
        {reauthDialog}
      </>
    );
  const expired = () => clearSession('Your session ended. Sign in again.');
  const clientOnly = !!features && !features.curation && !features.administration;
  const noCollections = collectionsReady && collections.length === 0 && !collectionSearch;
  const selectedCollection =
    selectedCollectionExact?.id === collection
      ? selectedCollectionExact
      : collections.find((c) => c.id === collection);
  const accountName = account?.id === actor.user_id ? account.display_name || account.username : '';
  const canCurate = curatorReady;
  // Queue mode is Review's, so only people who curate get it.
  const reviewQueue = canCurate && route.from === 'review' ? route.queue : '';
  const canAdminister = !!features?.administration && actor.administrator;
  // Only pages whose content the box filters get a search box.
  const searchable =
    route.page === 'metadata' ||
    route.page === 'preparation' ||
    (route.page === 'lists' && !route.list);
  const libraryType = selectedCollection ? collectionTypeOf(selectedCollection) : undefined;
  // The entry page's menu acts on the entry it has loaded.
  const entryActions = (item: Item): EntryActions => ({
    onAddToList: () => setListAddition({ item: listTarget(item) }),
    onActivity: () => navigate({ page: 'activity', item: item.id }),
    onManageAccess: () => {
      setMenuOpen(false);
      navigate({ page: 'settings', section: 'people', collection: item.collection_id });
    },
    onRestore: () => void changeItemVisibility(item, false),
    onRemove: () => setRemoval(item),
  });
  // Extra formats and Activity open from several places; their way back
  // goes to the page they were opened from, named by it, and to their
  // section of Settings when opened from an address.
  const origin = navigation.originPage();
  const originName = !origin
    ? 'Settings'
    : origin.page !== 'entry'
      ? pageTitles[origin.page]
      : entryItem?.id === route.item && route.item
        ? entryItem.title
        : 'Back';
  const settingsReturn = (
    <nav className="entry-return" aria-label="Page navigation">
      <button
        type="button"
        onClick={() => {
          setMenuOpen(false);
          navigation.leavePage({
            page: 'settings',
            section: route.page === 'activity' ? 'activity' : 'storage',
          });
        }}
      >
        ‹ {originName}
      </button>
    </nav>
  );
  const backToLibrary = (
    <button type="button" onClick={() => goToPlace('library')}>
      Go to Library
    </button>
  );
  // A curator page for someone who may not use it says why, with a way back.
  const curatorOnly = curatorPages[route.page];
  const refused =
    !curatorOnly || !features ? undefined : !features.curation ? (
      <p className="notice" role="note">
        {curatorOnly} needs the private management address. This address is for browsing and
        playback. {backToLibrary}
      </p>
    ) : access.ready && !access.curate ? (
      <p className="notice" role="note">
        {curatorOnly} is for people who look after a collection. Your account can browse and play.{' '}
        {backToLibrary}
      </p>
    ) : undefined;
  const waitingForAccess = !!curatorOnly && !refused && !curatorReady;
  const listNouns = listAddition ? collectionType(listAddition.item.module).nouns : undefined;
  const capital = (word: string) => word[0].toUpperCase() + word.slice(1);
  const listLabel =
    listAddition && listNouns
      ? listAddition.track
        ? `${capital(listNouns.parts.at(-1)!.one)} ${listAddition.track} from ${listAddition.item.title}`
        : listAddition.source
          ? `${capital(listNouns.parts[0].one)} from ${listAddition.item.title}`
          : listAddition.item.title
      : '';

  function page() {
    if (refused) return refused;
    if (waitingForAccess)
      return <p role="status">Opening {pageTitles[route.page as keyof typeof pageTitles]}…</p>;
    switch (route.page) {
      // Another entry opened from this one (album grouping, or a save that
      // moved it) keeps the way back to Review. It is not a step of the queue,
      // so it gets none; Back returns to the queued entry.
      case 'entry':
        return (
          <EntryPage
            key={`${actor!.user_id}/${route.item}`}
            itemId={route.item}
            tab={route.tab}
            from={route.from}
            userId={actor!.user_id}
            curation={!!features?.curation}
            refresh={refresh}
            collectionTypes={collectionTypes}
            onOpenCredit={(collection, role, person) =>
              navigate({
                page: 'library',
                collection,
                view: 'credits',
                role,
                person,
                search: '',
                item: '',
              })
            }
            onTab={(tab, replace) => navigate({ tab }, replace ?? true)}
            onBack={() => {
              const queue = reviewQueue && decodeQueue(reviewQueue);
              if (queue) navigate(queueReturn(queue));
              else navigation.returnTo(route.from === 'review' ? 'metadata' : 'library');
            }}
            onCollection={(id) => {
              if (id !== collection) navigate({ collection: id }, true);
            }}
            onLoaded={setEntryItem}
            actions={entryActions}
            onOpenEntry={(other) =>
              openEntry(
                other,
                'overview',
                entryItem?.id === route.item ? entryItem.collection_id : undefined,
                route.from === 'review' ? 'review' : '',
              )
            }
            onAddPartToList={(item, source, track) =>
              setListAddition({ item: listTarget(item), source, track, audio: true })
            }
            queue={reviewQueue}
            onQueueStep={(other, queue) => openEntry(other, 'overview', undefined, 'review', queue)}
            onQueueLeave={() => navigate({ queue: '' }, true)}
            canAdminister={canAdminister}
            onOpenSettings={(section, id) =>
              navigate({ page: 'settings', section, collection: id })
            }
            onOpenWork={(work) => openWork(work, route.item)}
            reach={arrival.current?.item === route.item ? arrival.current.place : undefined}
            onChanged={() => setRefresh((value) => value + 1)}
            onSessionExpired={expired}
          />
        );
      case 'settings':
        return (
          <SettingsPage
            key={actor!.user_id}
            userId={actor!.user_id}
            collection={selectedCollection}
            collections={collections}
            collectionTypes={collectionTypes}
            curation={!!features?.curation}
            canAdminister={canAdminister}
            ready={
              !!features &&
              collectionsReady &&
              access.ready &&
              (!collection || !!selectedCollection)
            }
            collectionUnavailable={collectionUnavailable}
            curateAnywhere={access.curate}
            manageAnywhere={access.manage}
            noCollections={noCollections}
            section={route.section}
            onSection={navigation.openSection}
            onChooseCollection={(id) => navigate({ collection: id }, true)}
            onPage={(target) =>
              target === 'library-removed'
                ? navigate({ page: 'library', filter: 'removed' })
                : navigate({ page: target })
            }
            onCollectionCreated={(created) => {
              setRefresh((value) => value + 1);
              setCollectionRevision((value) => value + 1);
              navigate({ page: 'library', collection: created.id });
            }}
            onChanged={() => setRefresh((value) => value + 1)}
            onRecoveryCodesIssued={() => setRecovered(false)}
            onProfile={(next) => {
              if (next.id === actor!.user_id) adoptAccount(next);
            }}
            onSessionExpired={() =>
              clearSession('Your session ended. Sign in again; the last change was not saved.')
            }
          />
        );
      case 'lists':
        return (
          <CollectionLists
            key={`${actor!.user_id}/${collection}`}
            collection={collection}
            listId={route.list}
            search={search}
            canEdit={!!features?.curation && !!selectedCollection?.effective_permissions.can_curate}
            onSelect={(list) => navigate({ list, item: '' })}
            onEntry={(item) => openEntry(item)}
            onPrepare={(item) => navigate({ page: 'preparation', item, list: '' })}
            onSessionExpired={expired}
          />
        );
      case 'preparation':
        return (
          <LazyManagement
            key="library-preparation"
            name="library-preparation"
            loadingLabel="Opening extra formats…"
            props={{
              restore: navigation.restore,
              navigationRevision: navigation.revision,
              userId: actor!.user_id,
              pages: navigation.pages,
              onMore: () => navigation.setPages(navigation.pages + 1),
              collection,
              search,
              attention: route.attention,
              preset: route.preparationPreset,
              itemId: route.item,
              batchId: route.batch,
              onQuery: navigate,
              onChanged: () => setRefresh((v) => v + 1),
              onSessionExpired: expired,
            }}
          />
        );
      case 'activity':
        return (
          <LazyManagement
            key="library-activity"
            name="library-activity"
            loadingLabel="Opening activity…"
            props={{
              collection,
              collections,
              itemId: route.item,
              batchId: route.batch,
              onQuery: navigate,
              onTask: (
                target: string,
                item: string,
                itemCollection: string,
                preparationPreset?: BrowseLocation['preparationPreset'],
              ) =>
                (target === 'review' || target === 'metadata') && item
                  ? openEntry(item, 'identity', itemCollection)
                  : target === 'review' || target === 'metadata'
                    ? navigate({
                        page: 'metadata',
                        item: '',
                        batch: '',
                        collection: itemCollection,
                      })
                    : navigate({
                        page: target as BrowseLocation['page'],
                        item,
                        collection: itemCollection,
                        batch: '',
                        ...(preparationPreset ? { preparationPreset } : {}),
                      }),
              onChanged: () => setRefresh((v) => v + 1),
              onSessionExpired: expired,
            }}
          />
        );
      case 'imports':
        return (
          <LazyManagement
            key={`library-imports:${actor!.user_id}:${collection}`}
            name="library-imports"
            loadingLabel="Opening Add…"
            props={{
              userId: actor!.user_id,
              collection,
              collections,
              selected: selectedCollection,
              selectedRead: selectedReadState,
              onRetrySelected: retrySelected,
              itemId: route.item,
              attach: route.attach,
              tab: route.tab,
              onQuery: navigate,
              onReview: (change: Record<string, string>) =>
                navigate({
                  page: 'metadata',
                  item: '',
                  ingest: '',
                  intake: '',
                  tab: '',
                  ...change,
                }),
              onChanged: () => setRefresh((v) => v + 1),
              onSessionExpired: expired,
            }}
          />
        );
      case 'metadata':
        return (
          <LazyManagement
            key="library-metadata"
            name="library-metadata"
            loadingLabel="Opening Review…"
            props={{
              restore: navigation.restore,
              navigationRevision: navigation.revision,
              userId: actor!.user_id,
              collection,
              search,
              intake: route.intake,
              tab: route.tab,
              reason: route.reason,
              system: route.system,
              batchId: route.batch,
              groupIds: route.group,
              ingestId: route.ingest,
              itemId: route.item,
              collectionTypes,
              onScreen: (change: Partial<BrowseLocation>, row?: string) => {
                if (row) navigation.rememberFocus(row);
                navigate({ batch: '', group: '', ...change, item: '' });
              },
              onLeaveScreen: () => navigation.leaveScreen({ batch: '', group: '' }),
              onLibrary: (item: { collection_id: string; id: string; deleted?: boolean }) =>
                navigate({
                  page: 'library',
                  collection: item.collection_id,
                  item: item.id,
                  search: '',
                  filter: item.deleted ? 'removed' : 'all',
                }),
              onOpenEntry: (
                item: string,
                itemCollection: string,
                queue?: string,
                place?: EntryPlace,
              ) =>
                openEntry(item, place?.tab ?? 'overview', itemCollection, 'review', queue, place),
              onOpenWork: (work: string) => openWork(work),
              onQuery: navigate,
              onCounts: setReviewCounts,
              onChanged: () => setRefresh((value) => value + 1),
              onSessionExpired: expired,
              canAdminister,
              onOpenSettings: (section: string, id: string) =>
                navigate({ page: 'settings', section, collection: id }),
            }}
          />
        );
      default:
        return (
          <LibraryPage
            route={route}
            userId={actor!.user_id}
            pages={navigation.pages}
            onPages={navigation.setPages}
            restore={navigation.restore}
            navigationRevision={navigation.revision}
            curation={!!features?.curation}
            canCurate={canCurate}
            canAdminister={canAdminister}
            canAddAnywhere={canCurate}
            collectionTypes={collectionTypes}
            collection={selectedCollection}
            noCollections={noCollections}
            refresh={refresh}
            onNavigate={navigate}
            onOpenEntry={(item, tab, itemCollection) => openEntry(item, tab, itemCollection)}
            onAddTrackToList={(item, source, track) =>
              setListAddition({ item, source, track, audio: true })
            }
            onCreateCollection={() => openSettings('collections')}
            onAdd={() => navigate({ page: 'imports' })}
            onRefresh={() => setRefresh((v) => v + 1)}
            onFailure={handleFailure}
            onCount={setLibraryCount}
            onSessionExpired={expired}
          />
        );
    }
  }

  // Links to the app's own pages (the sidebar's name, links inside pages)
  // move through navigate, so unsaved work gets the app's own question.
  return (
    <div className="shell" onClick={navigation.followLink}>
      <a className="skip-link" href="#workspace">
        Skip to content
      </a>
      <Sidebar
        place={placeOf(route)}
        curate={canCurate}
        reviewCount={canCurate ? (reviewCounts?.needs_you ?? 0) : 0}
        running={running}
        accountName={accountName}
        menuOpen={menuOpen}
        onMenu={setMenuOpen}
        onPlace={goToPlace}
        onCollection={chooseCollection}
        onRunning={() => navigate({ page: 'activity' })}
        onSignOut={() => void signOut()}
        choices={{
          collections,
          selected: selectedCollection,
          selectedId: collection,
          search: collectionSearch,
          onSearch: setCollectionSearch,
          loading: collectionLoading,
          ready: collectionsReady,
          error: collectionError,
          more: !!collectionCursor,
          onRetry: () => setCollectionRevision((value) => value + 1),
          onMore: () => void moreCollections(),
        }}
      />
      <main id="workspace" tabIndex={-1}>
        {route.page !== 'entry' && (
          <header
            className={route.page === 'library' ? 'page-heading library-heading' : 'page-heading'}
          >
            <div>
              <h1>{pageTitles[route.page]}</h1>
            </div>
            {route.page === 'library' && libraryCount && (
              <span className="collection-count">{libraryCount}</span>
            )}
          </header>
        )}
        <UploadBar
          onShow={(importId) => navigate({ page: 'imports', item: importId })}
          onShowEntry={(item) => openEntry(item, 'attachments')}
        />
        {recovered && (
          <p role="status" className="notice">
            Account recovered. Save new recovery codes before signing out.{' '}
            <button onClick={() => openSettings('sign-in')}>Save new recovery codes</button>
          </p>
        )}
        {!recovered && (
          <RecoveryCodesPrompt
            key={`recovery-prompt:${actor.user_id}`}
            hidden={route.page === 'settings' && route.section === 'sign-in'}
            onSetUp={() => openSettings('sign-in')}
            onSessionExpired={expired}
          />
        )}
        {clientOnly && (
          <div className="notice" role="note">
            <strong>Browse and play only at this address.</strong> To make changes, use the private
            management address printed by the server. Never expose that address publicly.
          </div>
        )}
        {/* Add shows this failure itself, next to the controls that wait on it. */}
        {showsReadFailure(selectedReadState, !!selectedCollection) && route.page !== 'imports' && (
          <p className="notice error" role="alert">
            {selectedReadState.error}{' '}
            <button type="button" onClick={retrySelected}>
              Retry
            </button>
          </p>
        )}
        {collectionUnavailable && route.page !== 'settings' && (
          <p className="notice" role="note">
            The collection in this address is unavailable or you no longer have access. Showing all
            collections.
          </p>
        )}
        {selectedCollection?.content_permissions.message && route.page !== 'entry' && (
          <ContentNotice collection={selectedCollection} />
        )}
        {(route.page === 'activity' || route.page === 'preparation') && settingsReturn}
        {searchable && !refused && (
          <div className="toolbar">
            <label className="search">
              <span aria-hidden="true">⌕</span>
              <SearchInput
                value={search}
                maxLength={256}
                onChange={(e) => navigate({ search: e.target.value, item: '' }, true)}
                onClear={() => navigate({ search: '', item: '' }, true)}
                placeholder={
                  route.page === 'lists'
                    ? 'Find a list'
                    : searchPlaceholder(libraryType ? [libraryType] : knownCollectionTypes())
                }
                aria-label={route.page === 'lists' ? 'Search lists' : 'Search collection'}
              />
            </label>
          </div>
        )}
        {digitalAdmissions.map((receipt) => (
          <p
            key={receipt.key}
            role={receipt.error ? 'alert' : 'status'}
            className={receipt.error ? 'notice error' : 'notice'}
          >
            {receipt.title}:{' '}
            {receipt.error
              ? `${receipt.failure === 'rejected' ? 'Match search refused.' : 'Match search not confirmed.'} ${receipt.error}`
              : 'Looking for a match…'}{' '}
            {receipt.error && (
              <button
                disabled={receipt.unreadable}
                onClick={() => void submitDigitalAlbum(receipt).catch(() => {})}
              >
                Retry match search
              </button>
            )}
            {(receipt.failure === 'rejected' || (receipt.unreadable && !!receipt.itemId)) && (
              <button onClick={() => dismissDigitalSubmission(receipt)}>
                {receipt.unreadable ? 'Discard unreadable receipt' : 'Dismiss'}
              </button>
            )}
          </p>
        ))}
        {notice && (
          <div role="status" className="notice">
            {notice}
            <button onClick={() => setNotice('')} aria-label="Dismiss notice">
              ×
            </button>
          </div>
        )}
        {error && (
          <div role="alert" className="notice error">
            {error}
            <button onClick={() => setError('')} aria-label="Dismiss error">
              ×
            </button>
          </div>
        )}
        {page()}
      </main>
      <MediaDock key={actor.user_id} onSessionExpired={expired} />
      {removal && (
        <LazyManagement
          key={removal.id}
          name="curation"
          part="RemoveEntryDialog"
          props={{
            item: removal,
            onClose: () => setRemoval(undefined),
            onSessionExpired: expired,
            onDone: ({
              removed,
              kept,
              freed,
              later,
            }: {
              removed?: Item;
              kept?: boolean;
              freed?: number;
              later?: boolean;
            }) => {
              const entry = removal;
              setRemoval(undefined);
              if (kept) {
                setNotice(
                  `Deleted the files of “${entry.title}”${afterDeleting({ freed, later })} The entry stays.`,
                );
                if (route.page !== 'entry') navigate({ item: entry.id });
              } else if (freed !== undefined) {
                setNotice(`Deleted “${entry.title}” permanently${afterDeleting({ freed, later })}`);
                navigate({ page: 'library', item: '' });
              } else if (removed) {
                setNotice('Entry removed.');
                navigate({ page: 'library', filter: 'removed', item: removed.id });
              }
              setRefresh((value) => value + 1);
            },
          }}
        />
      )}
      {listAddition && (
        <CollectionListChooser
          key={`${actor.user_id}/${listAddition.item.id}/${listAddition.source}/${listAddition.track}`}
          userId={actor.user_id}
          collectionId={listAddition.item.collection_id}
          itemId={listAddition.item.id}
          kind={
            listAddition.audio
              ? collectionType(listAddition.item.module).lists.parts
              : collectionType(listAddition.item.module).lists.whole
          }
          label={listLabel}
          source={listAddition.source}
          track={listAddition.track}
          onClose={() => setListAddition(undefined)}
          onOpen={(list) => {
            setListAddition(undefined);
            navigate({
              page: 'lists',
              collection: listAddition.item.collection_id,
              list,
              item: '',
            });
          }}
          onSessionExpired={expired}
        />
      )}
      {reauthDialog}
    </div>
  );
}

function ContentNotice({ collection }: { collection: Collection }) {
  return (
    <div className="notice" role="note">
      <strong>
        {collection.content_permissions.status === 'legacy_unassigned'
          ? 'Collection type not assigned.'
          : 'Collection content is read-only.'}
      </strong>{' '}
      {collection.content_permissions.message}
      {collection.content_permissions.administrator_commands?.map((command) => (
        <code className="admin-command" key={command}>
          {command}
        </code>
      ))}
    </div>
  );
}

moveOldLinks();
initializeAppearance();
createRoot(document.getElementById('root')!).render(<App />);
