import { audioFormat, freezeTrackOrder } from './import-file-order';
import { albumRoot as isAlbumFolder, intakeBatches } from './intake-plan';
import { importPreparation, type ImportPreparationChoice } from '../shared/audio-profiles';
import IngestStatus from './ingest-status';
import React, {
  useEffect,
  useRef,
  useState,
  api,
  requestErrorMessage,
  isApiRequestError,
  retainUnchanged,
  collectionTypeOf,
} from '@collector/runtime';
import { type UploadProgress } from './package-upload';
import { loadDraft, saveDraft } from './intake-drafts';
import {
  name,
  digitalPackage,
  checkSummary,
  withFolderIds,
  folderKey,
  type S,
  type Session,
  type Member,
  type Plan,
  type Package,
  type Item,
  type FolderLayout,
  type PendingManifest,
} from './add-model';
import { transfers, originalFiles, transferBatch, uploadLabel } from './add-upload';
import {
  groupFolders,
  ungroup,
  takeOutOfGroup,
  skipFolder,
  bringBack,
  openSuggestions,
  purchaseForAll,
  withoutPurchase,
  foldersToSend,
} from './add-grouping-model';
import { SourceChooser } from './add-sources';
import {
  sourceChoice,
  folderLayoutAsked,
  carryCheck,
  freshCarry,
  type Carry,
  type ReceiptFiles,
  type SourceChoice,
} from './add-sources-model';
import { collectionWait, idleRead, type SelectedRead } from '../shared/selected-collection-model';
import { CheckStep } from './add-check-step';
import { AfterImport, SavedImports, ReceiptsWaiting } from './add-after-import';
import { finishStarting } from './add-after-import-model';
import { useReadAlerts } from '../shared/read-alerts';

// The Add page. It holds the page's state (useImportsPage) and composes the
// parts: sources (A3), the check step (A1) with grouping (A2), and after the
// import (A4). Owned by chunk A1.
// `tab` is the source chosen on the page (add-sources-model.ts).
export type Props = {
  userId: string;
  collection: string;
  itemId: string;
  attach?: string;
  tab?: string;
  collections: S['PresentedCollection'][];
  selected?: S['PresentedCollection'];
  selectedRead?: SelectedRead;
  onRetrySelected?: () => void;
  onQuery: (
    v: { item?: string; collection?: string; attach?: string; tab?: string },
    replace?: boolean,
  ) => void;
  onReview: (change: { intake?: string; ingest?: string; tab?: string }) => void;
  onChanged: () => void;
  onSessionExpired: () => void;
};

// A check taken to another collection (the album-type chooser in
// the check step). The shell draws Add again for the new collection, which
// takes this, by person and collection, and checks the same files or server
// folders there. The check left behind, with its grouping choices, stays
// saved in its own collection. A hand-over expires after a few minutes
// (freshCarry).
type CarriedCheck = Extract<Carry<File>, { kind: 'files' | 'inbox' }>;
const carriedChecks = new Map<string, { value: CarriedCheck; at: number }>();

function useImportsPage({
  userId,
  collection,
  itemId,
  attach = '',
  tab = '',
  collections,
  selected,
  selectedRead = idleRead,
  onRetrySelected = () => {},
  onQuery,
  onReview,
  onChanged,
  onSessionExpired,
}: Props) {
  const [session, setSession] = useState<Session>(),
    [admissionJob, setAdmissionJob] = useState<S['JobView']>(),
    [members, setMembers] = useState<Member[]>([]),
    [cursor, setCursor] = useState<string | null>(null),
    [error, setError] = useState(''),
    [busy, setBusy] = useState(false),
    [tick, setTick] = useState(0),
    [files, setFiles] = useState<File[]>([]),
    [packages, setPackages] = useState<Package[]>([]),
    [plans, setPlans] = useState<Plan[]>([]),
    [flacUnavailable, setFlacUnavailable] = useState<string | null>(null),
    [unassigned, setUnassigned] = useState<string[]>([]),
    [unassignedPage, setUnassignedPage] = useState(0),
    [automatic, setAutomatic] = useState(true),
    [audioChoice, setAudioChoice] = useState<ImportPreparationChoice>('default'),
    [opusReview, setOpusReview] = useState<{
      collection: string;
      userId: string;
      plans: Plan[];
      settings: S['OpusImportDefault'];
    }>(),
    [source, setSource] = useState<'browser' | 'inbox'>('browser'),
    [manual, setManual] = useState<boolean>(),
    [inboxes, setInboxes] = useState<S['InboxSourceView'][]>(),
    [label, setLabel] = useState(''),
    [selectedInbox, setSelectedInbox] = useState<string[]>([]),
    [pageCount, setPageCount] = useState(1),
    [hydrated, setHydrated] = useState(''),
    [pending, setPending] = useState<PendingManifest>(),
    [destination, setDestination] = useState<Item | null>(null),
    [transfer, setTransfer] = useState<{
      running: boolean;
      progress?: UploadProgress;
      error?: string;
    }>();
  const [problems, setProblems] = useState<{ items: Member[]; more: boolean }>({
    items: [],
    more: false,
  });
  const [suggestions, setSuggestions] = useState<S['AlbumGroupSuggestion'][]>([]);
  const suggestionBox = useRef<HTMLElement>(null);
  const suggestionList = useRef(0);
  // Grouping (A2): suggestions the person turned down, and the rows ticked to
  // group by hand. Both hold keys, never list positions, and start empty for
  // each check and each collection.
  const [dismissed, setDismissed] = useState(new Set<string>()),
    [ticked, setTicked] = useState(new Set<string>());
  // Sources (A3): the source showing, and a receipt whose files are being
  // added. The receipt fills in the next check's purchase details, is saved
  // with the check and the pending manifest, and once the import starts waits
  // in its own record until it is recorded on the new entry (A4).
  const choice = sourceChoice(tab, source, !!attach);
  const [receipt, setReceipt] = useState<ReceiptFiles>();
  // "No files, just record it" stays mounted once opened, so typed details
  // survive a look at another source.
  useEffect(() => {
    if (choice === 'record') setManual(true);
  }, [choice]);
  function chooseSource(next: SourceChoice) {
    if (next === 'computer') setSource('browser');
    else if (next === 'server') setSource('inbox');
    onQuery({ tab: next }, true);
  }
  // Opened from an entry's Files tab: that entry is the destination.
  useEffect(() => {
    if (!attach) {
      return;
    }
    let current = true;
    void api<Item>(`/items/${attach}`)
      .then((value) => {
        if (!current) return;
        if (value.collection_id === collection) setDestination(value);
        else {
          onQuery({ attach: '' });
          fail(
            new Error(
              `${value.title} is in another collection. Choose that collection to add files to it.`,
            ),
          );
        }
      })
      .catch((error) => {
        if (current) fail(error);
      });
    return () => {
      current = false;
    };
  }, [attach, collection]);
  const [folderLayout, setFolderLayout] = useState<FolderLayout>('auto');
  // Both sets hold folder keys (`folderKey`), never list positions, and start
  // empty for each check and each collection.
  // Folders that have needed a decision since this check began. They stay in
  // the decision list once settled, so a row does not jump away while the
  // person is working on it.
  const [raised, setRaised] = useState(new Set<string>());
  // Folders whose details the person opened from the row's menu. Folders that
  // need a decision are always open; this set never changes what needs one.
  const [expanded, setExpanded] = useState(new Set<string>()),
    [readyLimit, setReadyLimit] = useState(100),
    [preserveOnly, setPreserveOnly] = useState(false);
  const [reviewVersion, setReviewVersion] = useState(0);
  const [loadingMembers, setLoadingMembers] = useState(false),
    [loadedPages, setLoadedPages] = useState(0);
  // The shell may still be loading the collection list; it passes the one the
  // address names as `selected` once it has it, even past the list's first page.
  const currentCollection =
    selected?.id === collection ? selected : collections.find((c) => c.id === collection);
  const layoutAsked = folderLayoutAsked(
    plans,
    collection,
    currentCollection,
    (value) => collectionTypeOf(value).add.asksFolderLayout,
  );
  const musicCollection = layoutAsked === true;
  // Choosing files from this computer, receipts and "just record it" need the
  // collection's type; until it is known they wait and the page says why.
  // Anything else (the server folder, finishing a started import) goes on.
  const collectionStatus = collectionWait(layoutAsked !== undefined, selectedRead);
  const scope = useRef(new AbortController());
  const draftKey = `collector:intake-draft:${userId}:${collection}`;
  const pendingKey = draftKey + ':manifest';
  const opusDefault =
    opusReview?.collection === collection &&
    opusReview.userId === userId &&
    opusReview.plans === plans
      ? opusReview.settings
      : undefined;
  useEffect(() => {
    setOpusReview(undefined);
    if (!collection || !musicCollection || !plans.length) return;
    const controller = new AbortController();
    void api<S['CdLibrarySettings']>(`/collections/${collection}/cd-settings`, {
      signal: controller.signal,
    })
      .then((settings) => {
        if (!controller.signal.aborted)
          setOpusReview({
            collection,
            userId,
            plans,
            settings: settings.opus_import ?? { scope: 'off', bitrate_kbps: 128 },
          });
      })
      .catch((e) => {
        if (!controller.signal.aborted) fail(e);
      });
    return () => controller.abort();
  }, [collection, musicCollection, userId, plans]);
  const sourceBusy = busy || hydrated !== draftKey;
  const reviewLocked = sourceBusy || !!pending;
  function fail(e: unknown) {
    if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
    else setError(requestErrorMessage(e));
  }
  // `doing` says what the page is busy with while it runs (reading files,
  // checking folders, saving the import).
  const [doing, setDoing] = useState('');
  async function mutate(action: () => Promise<void>, what = 'Working…') {
    const signal = scope.current.signal;
    setBusy(true);
    setDoing(what);
    setError('');
    try {
      await action();
    } catch (e) {
      if (!signal.aborted) fail(e);
    } finally {
      if (!signal.aborted) setBusy(false);
    }
  }
  useEffect(() => {
    scope.current = new AbortController();
    setSession(undefined);
    setBusy(false);
    setAdmissionJob(undefined);
    setMembers([]);
    setError('');
    setHydrated('');
    setFolderLayout('auto');
    setPackages([]);
    setRaised(new Set());
    setExpanded(new Set());
    setDismissed(new Set());
    setTicked(new Set());
    setReadyLimit(100);
    setPlans([]);
    setPending(undefined);
    setFiles(originalFiles.get(draftKey) || []);
    setInboxes(undefined);
    const draftSignal = scope.current.signal;
    void Promise.all([
      loadDraft<{
        packages: Package[];
        plans: Plan[];
        unassigned: string[];
        source: 'browser' | 'inbox';
        automatic: boolean;
        prepare?: boolean;
        audioChoice?: ImportPreparationChoice;
        folderLayout?: FolderLayout;
        receipt?: ReceiptFiles;
      }>(draftKey),
      loadDraft<PendingManifest>(pendingKey),
    ])
      .then(([d, p]) => {
        if (draftSignal.aborted) return;
        setPackages(withFolderIds(d?.packages || []));
        setPlans(d?.plans || []);
        setUnassigned(d?.unassigned || []);
        setSource(d?.source || 'browser');
        setFolderLayout(d?.folderLayout ?? 'auto');
        setAutomatic(d?.automatic ?? true);
        setAudioChoice(d?.audioChoice ?? (d?.prepare ? 'flac' : 'default'));
        setReceipt(d?.receipt?.collection === collection ? d.receipt : undefined);
        setPending(p);
        setHydrated(draftKey);
      })
      .catch((e) => {
        if (!draftSignal.aborted) fail(e);
      });
    const signal = scope.current.signal;
    if (collection)
      api<S['InboxSourceView'][]>(`/collections/${collection}/inboxes?packages=false`, { signal })
        .then((p) => {
          if (!signal.aborted) {
            setInboxes(p);
            setLabel(p[0]?.label || '');
          }
        })
        .catch((e) => {
          if (!signal.aborted) fail(e);
        });
    return () => scope.current.abort();
  }, [userId, collection]);
  const draft = React.useMemo(
    () => ({ packages, plans, unassigned, source, automatic, audioChoice, folderLayout, receipt }),
    [packages, plans, unassigned, source, automatic, audioChoice, folderLayout, receipt],
  );
  const [savedDraft, setSavedDraft] = useState<typeof draft>();
  useEffect(() => {
    if (hydrated !== draftKey || !draft.packages.length) return;
    let active = true;
    void saveDraft(draftKey, draft)
      .then(() => {
        if (active) setSavedDraft(draft);
      })
      .catch((error) => {
        if (active) fail(error);
      });
    return () => {
      active = false;
    };
  }, [draft, draftKey, hydrated]);
  useEffect(() => {
    setPageCount(1);
    setLoadedPages(0);
    setLoadingMembers(false);
    setMembers([]);
    setCursor(null);
  }, [itemId]);
  // The open import reads itself again every two seconds. A failed read's
  // alert goes away once a later read succeeds. An import that isn't there
  // (discarded, or never this person's) is said once and not read again.
  const reads = useReadAlerts();
  const [missing, setMissing] = useState('');
  // Another import's alert goes when another one opens; a read that keeps
  // failing for this one keeps its alert between polls.
  useEffect(() => {
    reads.succeeded('import');
  }, [itemId]);
  useEffect(() => {
    if (!itemId) return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      try {
        const s = await api<Session>(`/intakes/${itemId}`, { signal: controller.signal });
        const job =
          s.state === 'draft'
            ? undefined
            : await api<S['JobView']>(`/jobs/${itemId}`, { signal: controller.signal });
        let next: string | null = null;
        const loaded: Member[] = [];
        for (let n = 0; n < pageCount; n++) {
          const p: { items: Member[]; next_cursor: string | null } = await api(
            `/intakes/${itemId}/members?limit=32${next ? '&cursor=' + next : ''}`,
            { signal: controller.signal },
          );
          loaded.push(...p.items);
          next = p.next_cursor;
          if (!next) break;
        }
        const trouble =
          s.state === 'draft'
            ? { items: [] as Member[], next_cursor: null }
            : await api<{ items: Member[]; next_cursor: string | null }>(
                `/intakes/${itemId}/members?problems=true&limit=32`,
                { signal: controller.signal },
              );
        if (!controller.signal.aborted) {
          setProblems((current) =>
            retainUnchanged(current, { items: trouble.items, more: !!trouble.next_cursor }),
          );
          setSession((current) => retainUnchanged(current, s));
          setAdmissionJob((current) => retainUnchanged(current, job));
          setMembers((current) => retainUnchanged(current, loaded));
          setCursor(next);
          setLoadedPages(pageCount);
          const task = transfers.get(userId + ':' + itemId);
          setTransfer((current) => retainUnchanged(current, task ? { ...task } : undefined));
          reads.succeeded('import');
        }
      } catch (e) {
        if (controller.signal.aborted) return;
        if (isApiRequestError(e) && ['not_found', 'forbidden'].includes(e.code)) {
          reads.succeeded('import');
          setMissing(itemId);
          setLoadingMembers(false);
          return;
        }
        if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
        else reads.failed('import', requestErrorMessage(e));
      } finally {
        if (!controller.signal.aborted) setLoadingMembers(false);
      }
      if (!controller.signal.aborted) timer = setTimeout(poll, 2000);
    }
    void poll();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [itemId, userId, collection, tick, pageCount]);
  const reviewedPackages = pending?.packages ?? packages;
  const needsReviewedFiles =
    reviewedPackages.some((entry) => entry.package.source.kind === 'browser') && !files.length;
  const reviewedFolder =
    needsReviewedFiles &&
    reviewedPackages.some((entry) => entry.package.files.some((file) => file.name.includes('/')));

  function reselectReviewedFiles(selected: File[]) {
    const inventory = new Map(selected.map((file) => [name(file), file.size]));
    if (
      inventory.size !== selected.length ||
      reviewedPackages.some((entry) =>
        entry.package.files.some((file) => inventory.get(file.name) !== file.bytes),
      )
    ) {
      setError(
        'These aren’t the files this check was made from. Choose the same files, or start a new check instead.',
      );
      return;
    }
    setError('');
    setFiles(selected);
    originalFiles.set(draftKey, selected);
  }

  // Throws away a saved check that is still waiting for its files, so the
  // person can choose other files. Nothing has been sent yet: a check that
  // started an import is `pending` and is never thrown away here.
  async function discardCheck() {
    if (pending) return;
    await mutate(async () => {
      await saveDraft(draftKey, undefined);
      originalFiles.delete(draftKey);
      setPackages([]);
      setPlans([]);
      setUnassigned([]);
      setFiles([]);
      setSuggestions([]);
      setExpanded(new Set());
      setRaised(new Set());
      setDismissed(new Set());
      setTicked(new Set());
    }, 'Starting a new check…');
  }
  // "Not for this receipt": the receipt stops filling in this check, and the
  // purchase details it filled in on the folders are taken back (details
  // changed by hand since stay). A started import keeps what it sent.
  function dropReceipt() {
    const filled = receipt?.purchase;
    if (filled && !pending) setPackages((current) => withoutPurchase(current, filled));
    setReceipt(undefined);
  }
  function replaceReview(found: Plan[], unused: string[], selected: File[]) {
    const attachTarget = attach && destination?.id === attach ? destination : null;
    setReviewVersion((version) => version + 1);
    setPlans(found);
    const listed = withFolderIds(
      found.map((plan) => ({
        package: {
          album_tracks: plan.album_tracks,
          source: plan.source,
          files: plan.files,
          anchor_file_index: plan.anchors.find((anchor) => anchor.selected)?.file_index ?? null,
        },
        destination:
          attachTarget && found.length === 1
            ? {
                destination: 'existing',
                item_id: attachTarget.id,
                expected_revision: attachTarget.revision,
                copy_key:
                  plan.files.some((f) => audioFormat(f.name)) &&
                  !plan.files.some((f) => /\.(cue|toc)$/i.test(f.name))
                    ? 'Digital purchase'
                    : '',
              }
            : { destination: 'separate' },
        ...(attachTarget && found.length === 1 ? { destinationItem: attachTarget } : {}),
      })),
    );
    // A receipt being added fills in the purchase details of the folders it
    // can apply to; they stay visible and editable in the check.
    setPackages(receipt?.purchase ? purchaseForAll(listed, found, receipt.purchase) : listed);
    setUnassigned(unused);
    setUnassignedPage(0);
    setExpanded(new Set());
    setRaised(new Set());
    setDismissed(new Set());
    setTicked(new Set());
    setReadyLimit(100);
    setFiles(selected);
    originalFiles.set(draftKey, selected);
    setSuggestions([]);
    // Suggestions point at packages by position, so an answer for an earlier
    // file list is dropped.
    const list = ++suggestionList.current;
    // Names only: nothing is uploaded or read to suggest discs of one album.
    if (found.length > 1 && found.every((plan) => plan.music_actions_available))
      void api<S['AlbumGroupSuggestions']>('/album-group-suggestions', {
        method: 'POST',
        signal: scope.current.signal,
        body: JSON.stringify({
          collection_id: collection,
          names: found.map((plan) => plan.source.package_name),
        }),
      })
        .then((value) => {
          if (!scope.current.signal.aborted && list === suggestionList.current)
            setSuggestions(value.groups);
        })
        .catch((error) => {
          if (!scope.current.signal.aborted && list === suggestionList.current) fail(error);
        });
  }
  // Grouping handlers (A2). Each one goes through add-grouping-model.ts, which
  // keeps every folder in its place and never drops one.
  // The suggestion row goes away once its folders are grouped, and comes back
  // if the group is undone.
  function applySuggestion(group: S['AlbumGroupSuggestion']) {
    const open = openSuggestions([group], packages, new Set())[0];
    if (!open) return;
    setPackages((current) =>
      groupFolders(
        current,
        open.members.map((member) => member.index),
        group.key,
        group.title,
      ),
    );
    // Folders that join a group lose their ticks, so a tick hidden inside the
    // group row can't later pull a folder out of it.
    const joined = new Set(
      open.members.map((member) => packages[member.index] && folderKey(packages[member.index])),
    );
    setTicked((current) =>
      [...current].some((key) => joined.has(key))
        ? new Set([...current].filter((key) => !joined.has(key)))
        : current,
    );
    keepFocus();
  }
  function dismissSuggestion(key: string) {
    setDismissed((current) => new Set(current).add(key));
    keepFocus();
  }
  // The pressed button goes away with its row; keep focus in the check step.
  function keepFocus() {
    requestAnimationFrame(() =>
      (suggestionBox.current ?? document.querySelector<HTMLElement>('.check-folder'))?.focus(),
    );
  }
  function groupTicked(positions: number[]) {
    setPackages((current) => groupFolders(current, positions, crypto.randomUUID()));
    setTicked(new Set());
  }
  function ungroupFolders(key: string) {
    setPackages((current) => ungroup(current, key));
  }
  function takeOut(position: number) {
    setPackages((current) => takeOutOfGroup(current, position));
  }
  function skip(position: number) {
    const key = packages[position] && folderKey(packages[position]);
    setPackages((current) => skipFolder(current, position));
    if (key)
      setTicked((current) => {
        if (!current.has(key)) return current;
        const next = new Set(current);
        next.delete(key);
        return next;
      });
  }
  function restoreFolder(position: number) {
    setPackages((current) => bringBack(current, position));
  }
  function purchaseAll(purchase: S['DigitalPurchase'] | null) {
    setPackages((current) => purchaseForAll(current, plans, purchase));
  }

  async function chooseFiles(
    selected: File[],
    folder: boolean,
    layout: FolderLayout = folderLayout,
  ) {
    if (!selected.length) return;
    const signal = scope.current.signal;
    await mutate(async () => {
      if (selected.length > 100000)
        throw new Error('Too many files (limit 100,000). Split the folder into several imports.');
      const input = selected.map((file) => ({ name: name(file), bytes: file.size, sha256: null }));
      const found: Plan[] = [];
      const unused: string[] = [];
      if (folder) {
        const roots = new Set(selected.map((file) => file.webkitRelativePath.split('/')[0]));
        const [selectedDirectory] = roots;
        const albumRoot =
          layout === 'album' ||
          (layout === 'auto' && isAlbumFolder(selected.map((file) => file.webkitRelativePath)));
        const discovery = await api<S['IntakeDiscovery']>('/intake-discoveries', {
          method: 'POST',
          signal,
          body: JSON.stringify({
            collection_id: collection,
            directory: musicCollection && roots.size === 1 && !albumRoot ? selectedDirectory : null,
            files: input,
          }),
        });
        let cursor: string | null = null,
          unusedCursor: string | null = null;
        let packagesDone = false,
          unusedDone = false;
        do {
          const params = new URLSearchParams();
          if (cursor) params.set('cursor', cursor);
          if (unusedCursor) params.set('unassigned_cursor', unusedCursor);
          const page: S['IntakeDiscoveryPage'] = await api(
            `/intake-discoveries/${discovery.id}?${params}`,
            { signal },
          );
          if (!packagesDone) found.push(...page.packages.items);
          setFlacUnavailable(page.flac_unavailable ?? null);
          if (!unusedDone) unused.push(...page.unassigned_files.items);
          cursor = page.packages.next_cursor ?? null;
          unusedCursor = page.unassigned_files.next_cursor ?? null;
          packagesDone ||= !cursor;
          unusedDone ||= !unusedCursor;
        } while (!packagesDone || !unusedDone);
      } else {
        const plan = await api<S['IngestPlan']>('/ingests/plan', {
          method: 'POST',
          signal,
          body: JSON.stringify({
            collection_id: collection,
            packages: [
              {
                source: { kind: 'browser', label: null, package_name: selected[0].name },
                files: input,
                anchor_file_index: null,
              },
            ],
          }),
        });
        found.push(...plan.packages);
        setFlacUnavailable(plan.flac_unavailable ?? null);
      }
      signal.throwIfAborted();
      replaceReview(found, unused, selected);
      setFolderLayout(layout);
    }, 'Reading the files…');
  }

  async function previewInbox(names = selectedInbox, from = label) {
    const signal = scope.current.signal;
    await mutate(async () => {
      const found: Plan[] = [];
      for (let offset = 0; offset < names.length; offset += 64) {
        const packages = names.slice(offset, offset + 64).map((package_name) => ({
          source: { kind: 'inbox', label: from, package_name },
          files: [],
          anchor_file_index: null,
        }));
        const plan = await api<S['IngestPlan']>('/ingests/plan', {
          method: 'POST',
          signal,
          body: JSON.stringify({ collection_id: collection, packages }),
        });
        found.push(...plan.packages);
        setFlacUnavailable(plan.flac_unavailable ?? null);
      }
      signal.throwIfAborted();
      replaceReview(found, [], []);
    }, 'Checking the folders…');
  }
  // What the switch to another collection can take along (carryCheck). Only
  // something that can be checked again there is taken; otherwise the page
  // stays here, and the check step says what to do first.
  const carry = carryCheck(packages, files);
  function switchCollection(target: string) {
    if (carry.kind !== 'files' && carry.kind !== 'inbox') return;
    onQuery({ collection: target, item: '', attach: '' });
    // Moving can ask "Leave this page?" first (unsaved work elsewhere on the
    // page). The hand-over is stored only once the address has moved, so if
    // the person stayed, a later visit to that collection doesn't check these
    // files there without asking. The new page draws after this handler, so
    // it still finds the hand-over.
    if (new URLSearchParams(location.search).get('collection') === target)
      carriedChecks.set(`${userId}:${target}`, { value: carry, at: Date.now() });
  }
  // A check carried here from another collection is checked once this
  // collection's own saved check (if any) and type are known. One already
  // waiting here is never replaced: the person is told instead.
  useEffect(() => {
    if (hydrated !== draftKey || collectionStatus.kind !== 'ready') return;
    const key = `${userId}:${collection}`;
    const entry = carriedChecks.get(key);
    if (!entry) return;
    const value = freshCarry(entry, Date.now());
    if (!value) {
      carriedChecks.delete(key);
      return;
    }
    if (value.kind === 'inbox' && !inboxes) return;
    carriedChecks.delete(key);
    if (packages.length || pending) {
      setError(
        'This collection already has a check waiting, so the files weren’t checked again here. Finish it or start a new check, then choose the files again.',
      );
      return;
    }
    if (value.kind === 'files') {
      chooseSource('computer');
      void chooseFiles(value.files, value.folder);
      return;
    }
    if (!inboxes?.some((inbox) => inbox.label === value.label)) {
      setError(
        `The server folder “${value.label}” isn’t offered in this collection. Choose the folders again.`,
      );
      return;
    }
    chooseSource('server');
    setLabel(value.label);
    setSelectedInbox(value.names);
    void previewInbox(value.names, value.label);
  }, [hydrated, draftKey, collectionStatus.kind, inboxes]);
  async function chooseAnchor(position: number, fileIndex: number | null) {
    const signal = scope.current.signal;
    const selected = packages[position];
    await mutate(async () => {
      const value = await api<S['IngestPlan']>('/ingests/plan', {
        method: 'POST',
        signal,
        body: JSON.stringify({
          collection_id: collection,
          packages: [{ ...selected.package, anchor_file_index: fileIndex }],
        }),
      });
      signal.throwIfAborted();
      const plan = value.packages[0];
      setPlans((current) => current.map((p, i) => (i === position ? plan : p)));
      setPackages((current) =>
        current.map((p, i) =>
          i === position
            ? {
                ...p,
                package: {
                  ...p.package,
                  files: plan.files,
                  anchor_file_index: plan.anchors.find((a) => a.selected)?.file_index ?? null,
                },
              }
            : p,
        ),
      );
    }, 'Checking the folder again…');
  }
  function groupTitle(key: string, title: string) {
    setPackages((current) =>
      current.map((p) =>
        p.destination.destination === 'album_group' && p.destination.key === key
          ? { ...p, destination: { ...p.destination, title: title.trim() ? title : null } }
          : p,
      ),
    );
  }
  // What each folder needs, from its own plan only. The number of folders does
  // not change it (it used to open every folder when there were ten or fewer).
  const checked = React.useMemo(() => checkSummary(packages, plans), [packages, plans]);
  const missingAlbumSelection = packages.some(
    (entry, index) =>
      !entry.skipped &&
      (entry.package.album_tracks
        ? !entry.package.album_tracks.length
        : plans[index]?.music_layout?.needs_attention),
  );
  const missingCopy = packages.some(
    (p) => !p.skipped && p.destination.destination !== 'separate' && !p.destination.copy_key.trim(),
  );
  const needsDecision = (index: number) => checked.decide.includes(index);
  const decisionPositions = checked.decide;
  const readyPositions = checked.ready;
  function reviewedPackage(entry: Package, index: number): S['IntakePackage'] {
    const { package: selection, destination, manualFileGroups } = entry;
    const tracks = selection.album_tracks ?? plans[index]?.music_layout?.tracks;
    if (!tracks?.length) return { package: selection, destination };
    const ordered = freezeTrackOrder(selection.files, tracks, manualFileGroups ?? []);
    return {
      package: ordered === tracks ? selection : { ...selection, album_tracks: ordered },
      destination,
    };
  }
  async function start() {
    const signal = scope.current.signal;
    await mutate(async () => {
      let intent = pending;
      if (!intent) {
        // Skipped folders are never sent, so none of their files are uploaded.
        const included = foldersToSend(packages, packages.map(reviewedPackage));
        if (!included.length)
          throw new Error('Every folder is skipped. Bring one back to import it.');
        intent = {
          key: crypto.randomUUID(),
          packages: included,
          automatic: automatic && !preserveOnly,
          prepare: false,
          analysis: preserveOnly ? 'preserve_only' : 'automatic',
          audio_preparation:
            musicCollection && !preserveOnly ? importPreparation(audioChoice) : undefined,
          reviewed_opus_import:
            musicCollection && audioChoice === 'default' && !preserveOnly ? opusDefault : undefined,
          receipt: receipt?.collection === collection ? receipt : undefined,
        };
        await saveDraft(pendingKey, intent);
        signal.throwIfAborted();
        setPending(intent);
      }
      let saved: Session = intent.id
        ? await api<Session>(`/intakes/${intent.id}`, { signal })
        : await api<Session>('/intakes', {
            method: 'POST',
            signal,
            headers: { 'Idempotency-Key': intent.key },
            body: JSON.stringify({
              collection_id: collection,
              automatic_metadata: intent.automatic,
              analysis: intent.analysis ?? 'automatic',
              prepare_music: intent.prepare,
              audio_preparation: intent.audio_preparation,
              reviewed_opus_import: intent.reviewed_opus_import,
              expected_packages: intent.packages.length,
              expected_files: intent.packages.reduce((n, p) => n + p.package.files.length, 0),
            }),
          });
      intent = { ...intent, id: saved.id };
      await saveDraft(pendingKey, intent);
      signal.throwIfAborted();
      setPending(intent);
      onQuery({ item: saved.id, attach: '' });
      signal.throwIfAborted();
      setSession(saved);
      if (saved.state === 'draft') {
        for (const { start: i, end } of intakeBatches(
          intent.packages,
          saved.package_count,
          (p) => ({ files: p.package.files.length, bytes: JSON.stringify(p).length }),
        )) {
          saved = await api<Session>(`/intakes/${saved.id}/members`, {
            method: 'POST',
            signal,
            headers: { 'Idempotency-Key': intent.key + ':' + i },
            body: JSON.stringify({
              expected_revision: saved.revision,
              packages: intent.packages.slice(i, end),
            }),
          });
          signal.throwIfAborted();
          setSession(saved);
        }
        saved = await api<Session>(`/intakes/${saved.id}/start`, {
          method: 'POST',
          signal,
          headers: { 'Idempotency-Key': intent.key + ':start' },
          body: JSON.stringify({ expected_revision: saved.revision }),
        });
        signal.throwIfAborted();
        setSession(saved);
      }
      // A receipt moves to its own record before the manifest that carries it is
      // removed (finishStarting), so a crash between the two keeps it.
      await finishStarting(saveDraft, {
        userId,
        intake: saved.id,
        receipt: intent.receipt,
        draftKey,
        pendingKey,
      });
      signal.throwIfAborted();
      setPending(undefined);
      setPackages([]);
      setPlans([]);
      setReceipt(undefined);
      if (intent.receipt) window.dispatchEvent(new Event('collector-receipt-waiting'));
      // Both sources stay on this import's page, which follows it to the end.
      const selectedFiles = files.length ? files : originalFiles.get(userId + ':' + saved.id) || [];
      if (
        intent.packages.some((entry) => entry.package.source.kind === 'browser') &&
        selectedFiles.length
      ) {
        originalFiles.set(userId + ':' + saved.id, selectedFiles);
        void transferBatch(
          userId,
          saved.id,
          selectedFiles,
          uploadLabel(intent.packages.map((entry) => entry.package.source.package_name)),
        );
      }
      setTick((v) => v + 1);
      onChanged();
    }, 'Saving import…');
  }
  const reviewingAudioOutsideMusic = !musicCollection && packages.some(digitalPackage);
  const memberRow = (m: Member) => (
    <>
      <div className="row-text">
        <strong>{m.plan.default_title}</strong>
        <small>{m.plan.files.length} files</small>
        {m.import ? <IngestStatus summary={m.import} /> : <small>Waiting to start</small>}
        {m.error && (
          <>
            <p role="alert">{m.error}</p>
            <button
              disabled={busy}
              onClick={() =>
                void mutate(async () => {
                  setSession(
                    await api<Session>(
                      `/intakes/${session!.id}/members/${m.position}/destination`,
                      {
                        method: 'POST',
                        body: JSON.stringify({
                          expected_revision: session!.revision,
                          destination: { destination: 'separate' },
                        }),
                      },
                    ),
                  );
                  setTick((v) => v + 1);
                }, 'Saving…')
              }
            >
              Save as a separate entry
            </button>
          </>
        )}
      </div>
      <div className="intake-row-actions">
        {m.import?.phase === 'published' && m.import.target_item_id && (
          <button
            onClick={() =>
              window.dispatchEvent(
                new CustomEvent('collector-open-entry', {
                  detail: { item: m.import!.target_item_id, collection: m.import!.collection_id },
                }),
              )
            }
          >
            Open entry
          </button>
        )}
        {m.import_id && (
          <button
            onClick={() => onReview({ ingest: m.import_id!, tab: 'progress', intake: session!.id })}
          >
            Open in Review
          </button>
        )}
      </div>
    </>
  );
  return {
    userId,
    collection,
    itemId,
    attach,
    collections,
    onQuery,
    onReview,
    onChanged,
    onSessionExpired,
    session,
    setSession,
    admissionJob,
    setAdmissionJob,
    members,
    setMembers,
    cursor,
    setCursor,
    error,
    setError,
    busy,
    setBusy,
    tick,
    setTick,
    files,
    setFiles,
    packages,
    setPackages,
    plans,
    setPlans,
    flacUnavailable,
    unassigned,
    setUnassigned,
    unassignedPage,
    setUnassignedPage,
    automatic,
    setAutomatic,
    audioChoice,
    setAudioChoice,
    opusReview,
    setOpusReview,
    source,
    setSource,
    manual,
    setManual,
    inboxes,
    setInboxes,
    label,
    setLabel,
    selectedInbox,
    setSelectedInbox,
    pageCount,
    setPageCount,
    hydrated,
    setHydrated,
    pending,
    setPending,
    destination,
    setDestination,
    transfer,
    setTransfer,
    problems,
    setProblems,
    suggestions,
    setSuggestions,
    suggestionBox,
    suggestionList,
    folderLayout,
    setFolderLayout,
    expanded,
    setExpanded,
    raised,
    setRaised,
    readyLimit,
    setReadyLimit,
    preserveOnly,
    setPreserveOnly,
    reviewVersion,
    setReviewVersion,
    loadingMembers,
    setLoadingMembers,
    loadedPages,
    setLoadedPages,
    musicCollection,
    scope,
    draftKey,
    pendingKey,
    opusDefault,
    sourceBusy,
    reviewLocked,
    fail,
    mutate,
    draft,
    savedDraft,
    setSavedDraft,
    reviewedPackages,
    needsReviewedFiles,
    reviewedFolder,
    reselectReviewedFiles,
    discardCheck,
    replaceReview,
    applySuggestion,
    dismissSuggestion,
    dismissed,
    ticked,
    setTicked,
    groupTicked,
    ungroupFolders,
    takeOut,
    skip,
    restoreFolder,
    purchaseAll,
    chooseFiles,
    previewInbox,
    choice,
    chooseSource,
    receipt,
    setReceipt,
    dropReceipt,
    switchCollection,
    carry,
    doing,
    readAlert: reads.alert,
    importMissing: !!itemId && missing === itemId,
    chooseAnchor,
    groupTitle,
    missingAlbumSelection,
    missingCopy,
    needsDecision,
    decisionPositions,
    readyPositions,
    checked,
    reviewedPackage,
    start,
    reviewingAudioOutsideMusic,
    currentCollection,
    collectionStatus,
    onRetrySelected,
    memberRow,
  };
}
export type ImportsState = ReturnType<typeof useImportsPage>;

export default function Imports(props: Props) {
  const state = useImportsPage(props);
  const { userId, collection, itemId, onQuery, onReview, onSessionExpired, error, busy } = state;
  return (
    <section aria-label="Add">
      {error && (
        <p className="notice error" role="alert">
          {error}
        </p>
      )}
      {state.readAlert && (
        <p className="notice error" role="alert">
          {state.readAlert}
        </p>
      )}
      <ReceiptsWaiting key={userId} userId={userId} intake={itemId} onQuery={onQuery} />
      {itemId ? (
        <AfterImport state={state} />
      ) : (
        <>
          <SourceChooser state={state}>
            <CheckStep state={state} />
          </SourceChooser>
          <SavedImports
            key={`${userId}:${collection}`}
            collection={collection}
            onOpen={(s) => onQuery({ item: s.id, collection: s.collection_id })}
            onReview={() => onReview({ tab: 'added' })}
            onSessionExpired={onSessionExpired}
          />
        </>
      )}
      {busy && <p role="status">{state.doing}</p>}
    </section>
  );
}
