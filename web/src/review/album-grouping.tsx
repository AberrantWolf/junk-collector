import React, {
  useEffect,
  useRef,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
} from '@collector/runtime';
import type { components } from '../generated/api';
import { copySummary } from '../entry/copies-model';
import {
  buildGroupingDiscSummary,
  buildSamePhysicalCopyAssembly,
  canAssembleSamePhysicalCopy,
  canCombinePhysicalCopies,
  defaultDestinationId,
  entryDetailLine,
  entryLabel,
  metadataDiffers,
  sanitizeCopyMap,
} from './album-grouping-model';

type Item = components['schemas']['PresentedItem'];
type Coverage = components['schemas']['MusicAlbumCoverage'];
type Preview = components['schemas']['AlbumGroupPreview'];
type Request = components['schemas']['PreviewAlbumGroup'];
type Choices = components['schemas']['AlbumGroupChoices'];
type Undo = components['schemas']['AlbumGroupUndo'];

/**
 * Load music disc coverage for each music item in the list so grouping screens
 * can display disc numbers, track counts and match state. Read-only catalog
 * lookup; never opens payload files.
 */
function useMusicCoverages(items: readonly Item[]): Record<string, Coverage> {
  const key = items
    .filter((item) => item.supports_listening)
    .map((item) => `${item.id}:${item.revision}`)
    .join(',');
  const [coverages, setCoverages] = useState<Record<string, Coverage>>({});
  useEffect(() => {
    const musicItems = items.filter((item) => item.supports_listening);
    if (musicItems.length === 0) {
      setCoverages({});
      return;
    }
    const controller = new AbortController();
    Promise.all(
      musicItems.map(async (item) => {
        try {
          const coverage = await api<Coverage>(
            `/items/${encodeURIComponent(item.id)}/music-disc-coverage`,
            { signal: controller.signal },
          );
          return [item.id, coverage] as const;
        } catch {
          return null;
        }
      }),
    ).then((results) => {
      if (controller.signal.aborted) return;
      const next: Record<string, Coverage> = {};
      for (const entry of results) {
        if (entry) next[entry[0]] = entry[1];
      }
      setCoverages(next);
    });
    return () => controller.abort();
  }, [key]);
  return coverages;
}

export function GroupUndo({
  groupId,
  item,
  onChanged,
}: {
  groupId: string;
  item: Item;
  onChanged: () => void;
}) {
  const [status, setStatus] = useState<Undo>();
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const lifecycle = useRef(new AbortController());
  async function load(signal: AbortSignal) {
    try {
      const next = await api<Undo>(`/album-groups/${groupId}/undo`, { signal });
      if (!signal.aborted) setStatus(next);
    } catch (error) {
      if (!signal.aborted) setError(requestErrorMessage(error));
    }
  }
  useEffect(() => {
    const controller = new AbortController();
    lifecycle.current = controller;
    setStatus(undefined);
    setError('');
    setBusy(false);
    void load(controller.signal);
    return () => controller.abort();
  }, [groupId, item]);
  return (
    <section aria-label="Album grouping history">
      <h3>Album grouping history</h3>
      {error && <p role="alert">{error}</p>}
      {status && (
        <>
          {status.group.automatic && (
            <p>
              Grouped automatically from matching MusicBrainz discs. Undoing stops these entries
              from being grouped automatically again.
            </p>
          )}
          <p>{status.reason || 'Undo restores the separate entries.'}</p>
          <button
            disabled={busy || !status.can_undo}
            onClick={async () => {
              const signal = lifecycle.current.signal;
              setBusy(true);
              setError('');
              try {
                await api(`/album-groups/${groupId}/undo`, { method: 'POST', signal });
                await load(signal);
                if (!signal.aborted) onChanged();
              } catch (error) {
                if (!signal.aborted) setError(requestErrorMessage(error));
              } finally {
                if (!signal.aborted) setBusy(false);
              }
            }}
          >
            Undo album grouping
          </button>
        </>
      )}
    </section>
  );
}

// `cancelLabel` names where leaving goes back to: Review's and the
// Library's list, or the entry page's grouping section. `focusOnOpen`
// moves focus to the screen once it is drawn, for a caller that shows it in
// place of the page (it loads from curation.js, so the caller can't).
export default function AlbumGrouping({
  items,
  userId,
  onCompleted,
  onCancel,
  cancelLabel = 'Back to the list',
  focusOnOpen = false,
}: {
  items: Item[];
  userId: string;
  onCompleted: (destination: string, result: components['schemas']['AlbumGroupResult']) => void;
  onCancel: () => void;
  cancelLabel?: string;
  focusOnOpen?: boolean;
}) {
  const screen = useRef<HTMLElement>(null);
  useEffect(() => {
    if (focusOnOpen) screen.current?.focus();
  }, []);
  const coverages = useMusicCoverages(items);
  const [destination, setDestination] = useState(() => defaultDestinationId(items));
  const [choices, setChoices] = useState<Choices>({});
  const [preview, setPreview] = useState<Preview>();
  const [request, setRequest] = useState<Request>();
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const [copyMap, setCopyMap] = useState<Record<string, string>>({});
  const [positions, setPositions] = useState<Record<string, number>>({});
  const [discAssignments, setDiscAssignments] = useState<Record<string, number>>({});
  const [sameCopyChoice, setSameCopyChoice] = useState<boolean | null>(null);
  const lifetime = useRef(new AbortController());
  useEffect(() => () => lifetime.current.abort(), []);
  const copies = items.flatMap((item, index) =>
    item.specimens.map((copy) => ({
      ...copy,
      album: entryLabel(items, index, coverages),
    })),
  );
  const discSummary = React.useMemo(
    () =>
      buildGroupingDiscSummary(
        items,
        choices.identity_from || destination,
        coverages,
        discAssignments,
      ),
    [items, choices.identity_from, destination, coverages, discAssignments],
  );
  const showCopyCombine = canCombinePhysicalCopies(items);
  const canSameCopy = canAssembleSamePhysicalCopy(items, discSummary);
  const useSameCopy = canSameCopy && !showCopyCombine && (sameCopyChoice ?? true);
  const hasPhysicalDiscs = copies.some((copy) =>
    copy.components.some((component) => component.kind === 'optical_disc'),
  );
  const hasMetadataConflict = Boolean(
    preview?.conflicts.some((c) =>
      [
        'manual_title',
        'manual_subtitle',
        'identity_link',
        'domain_information',
        'artwork',
      ].includes(c.kind),
    ),
  );
  const hasMetadataChoice = Boolean(
    choices.title_from ||
      choices.subtitle_from ||
      choices.identity_from ||
      choices.domain_from ||
      choices.artwork_from,
  );
  const showMetadataOpen = metadataDiffers(items) || hasMetadataChoice || hasMetadataConflict;
  function change(next: Choices) {
    setChoices(next);
    setPreview(undefined);
  }
  const draftKey = `collector:group-draft:${userId}:${items
    .map((item) => item.id)
    .sort()
    .join(',')}`;
  useEffect(() => {
    try {
      const draft = JSON.parse(sessionStorage.getItem(draftKey) || 'null');
      if (draft) {
        if (draft.destination && items.some((i) => i.id === draft.destination)) {
          setDestination(draft.destination);
        }
        if (draft.choices) setChoices(draft.choices);
        if (draft.copyMap) setCopyMap(sanitizeCopyMap(items, draft.copyMap));
        if (draft.positions) setPositions(draft.positions);
        if (draft.discAssignments) setDiscAssignments(draft.discAssignments);
        if (typeof draft.sameCopyChoice === 'boolean') setSameCopyChoice(draft.sameCopyChoice);
      }
    } catch {}
  }, [draftKey]);
  useEffect(() => {
    sessionStorage.setItem(
      draftKey,
      JSON.stringify({ destination, choices, copyMap, positions, discAssignments, sameCopyChoice }),
    );
  }, [draftKey, destination, choices, copyMap, positions, discAssignments, sameCopyChoice]);
  async function review() {
    setBusy(true);
    setError('');
    try {
      const assemblies = useSameCopy
        ? buildSamePhysicalCopyAssembly(items, destination)
        : Object.entries(sanitizeCopyMap(items, copyMap)).reduce<
            { destination: string; sources: string[] }[]
          >((groups, [source, target]) => {
            if (!target) return groups;
            let group = groups.find((group) => group.destination === target);
            if (!group) {
              group = { destination: target, sources: [] };
              groups.push(group);
            }
            group.sources.push(source);
            return groups;
          }, []);
      const sameDisplayTitle = items.every((item) => item.title === items[0]?.title);
      const sameDisplaySubtitle = items.every((item) => item.subtitle === items[0]?.subtitle);
      const command: Request = {
        destination,
        entries: items.map((item) => ({ item_id: item.id, expected_revision: item.revision })),
        choices: {
          ...choices,
          title_from: choices.title_from ?? (sameDisplayTitle ? destination : null),
          subtitle_from: choices.subtitle_from ?? (sameDisplaySubtitle ? destination : null),
          assemblies,
          disc_positions: Object.entries(positions).map(([component_id, position]) => ({
            component_id,
            position,
          })),
          disc_assignments: Object.entries(discAssignments).map(
            ([source_representation_id, medium_position]) => ({
              source_representation_id,
              medium_position,
            }),
          ),
        },
      };
      const result = await api<Preview>('/album-groups/preview', {
        method: 'POST',
        body: JSON.stringify(command),
        signal: lifetime.current.signal,
      });
      setRequest(command);
      setPreview(result);
    } catch (error) {
      setError(requestErrorMessage(error));
    } finally {
      setBusy(false);
    }
  }
  return (
    <section ref={screen} className="care-review" aria-label="Check album grouping" tabIndex={-1}>
      <button className="care-return" onClick={onCancel}>
        {cancelLabel}
      </button>
      <h2>Combine entries into one album</h2>
      <h3>Entries to combine</h3>
      {items.map((item) => {
        const art = item.assets.find((a) => a.id === item.primary_artwork);
        const detail = entryDetailLine(item, coverages[item.id]);
        return (
          <div className="care-row" key={item.id}>
            {art ? (
              <img
                src={`/api/v1/collections/${item.collection_id}/assets/${art.id}/thumbnail`}
                alt={art.alt_text || `${item.title} cover`}
              />
            ) : (
              <span className="care-cover-empty" aria-label="No cover">
                ◇
              </span>
            )}
            <div className="row-text">
              <strong>{item.title}</strong>
              {detail && <small className="grouping-entry-detail">{detail}</small>}
              <small>
                {[
                  item.subtitle || 'No artist / edition text',
                  item.specimens.length === 1 ? '1 copy' : `${item.specimens.length} copies`,
                ].join(' · ')}
              </small>
            </div>
          </div>
        );
      })}
      {discSummary.rows.length > 0 && (
        <section className="grouping-discs" aria-label="Discs in this album">
          <h3>Discs in this album</h3>
          <p className="muted">
            Verify which album disc each import belongs to before combining.
            {discSummary.media.length > 1
              ? ` This release has ${discSummary.media.length} discs; partial sets are fine and you can add missing discs later.`
              : ' Disc order will be inferred from tags or folder names and can be edited afterward.'}
          </p>
          {discSummary.duplicatePositions.length > 0 && (
            <p className="notice error" role="alert">
              More than one import is set to{' '}
              {discSummary.duplicatePositions.map((position) => `Disc ${position}`).join(', ')}.
              Check whether one is a duplicate rip or choose different discs below.
            </p>
          )}
          {discSummary.unassignedCount > 0 && (
            <p className="notice" role="status">
              {discSummary.unassignedCount === 1
                ? '1 import isn’t matched to a disc yet.'
                : `${discSummary.unassignedCount} imports aren’t matched to a disc yet.`}{' '}
              {discSummary.media.length > 1
                ? 'Choose its disc below.'
                : 'You can assign discs after grouping.'}
            </p>
          )}
          {discSummary.missingPositions.length > 0 && (
            <p className="notice" role="status">
              Not yet included:{' '}
              {discSummary.missingPositions.map((position) => `Disc ${position}`).join(', ')}. You
              can combine these now; Review will note the missing{' '}
              {discSummary.missingPositions.length === 1 ? 'disc' : 'discs'} under Needs you until
              added or accepted as is.
            </p>
          )}
          <ul className="grouping-disc-list">
            {discSummary.rows.map((row) => {
              const sourceId = row.source.source_representation_id;
              const name = row.originLabel || row.source.file_label || row.itemTitle;
              const tracks =
                row.source.track_count != null
                  ? row.source.track_count === 1
                    ? '1 track'
                    : `${row.source.track_count} tracks`
                  : null;
              const autoPos = row.source.assigned_medium_position ?? row.source.medium_position;
              return (
                <li className="grouping-disc-row" key={sourceId}>
                  <div className="grouping-disc-meta">
                    <strong>
                      {row.effectivePosition != null
                        ? `Disc ${row.effectivePosition}`
                        : 'Disc unassigned'}
                      {' · '}
                      {name}
                    </strong>
                    <small>{[tracks, row.statusLabel].filter(Boolean).join(' · ')}</small>
                    {row.trackCountMismatch && (
                      <small className="grouping-disc-warning">
                        Track count ({row.source.track_count}) differs from Disc{' '}
                        {row.effectivePosition} on the release ({row.expectedTrackCount} tracks).
                      </small>
                    )}
                  </div>
                  {discSummary.media.length > 1 && (
                    <label>
                      Album disc
                      <select
                        aria-label={`Album disc for ${name}`}
                        value={discAssignments[sourceId] ?? ''}
                        onChange={(event) => {
                          const raw = event.target.value;
                          setDiscAssignments((current) => {
                            const next = { ...current };
                            if (!raw) delete next[sourceId];
                            else next[sourceId] = Number(raw);
                            return next;
                          });
                          setPreview(undefined);
                        }}
                      >
                        <option value="">
                          {autoPos != null ? `Keep current (Disc ${autoPos})` : 'Not assigned'}
                        </option>
                        {discSummary.media.map((medium) => (
                          <option key={medium.position} value={medium.position}>
                            Disc {medium.position} ({medium.track_count}{' '}
                            {medium.track_count === 1 ? 'track' : 'tracks'})
                          </option>
                        ))}
                      </select>
                    </label>
                  )}
                </li>
              );
            })}
          </ul>
          {canSameCopy && !showCopyCombine && (
            <label className="grouping-same-copy">
              <input
                type="checkbox"
                checked={useSameCopy}
                onChange={(event) => {
                  setSameCopyChoice(event.target.checked);
                  setPreview(undefined);
                }}
              />
              <span>
                These discs are from the same physical copy (combine into 1 copy with{' '}
                {discSummary.rows.length} {discSummary.rows.length === 1 ? 'disc' : 'discs'})
              </span>
            </label>
          )}
        </section>
      )}
      <label>
        Destination album
        <select
          aria-label="Destination album"
          value={destination}
          onChange={(event) => {
            setDestination(event.target.value);
            setPreview(undefined);
          }}
        >
          {items.map((item, index) => (
            <option key={item.id} value={item.id}>
              {entryLabel(items, index, coverages)}
            </option>
          ))}
        </select>
      </label>
      <details className="grouping-details" open={showMetadataOpen}>
        <summary>
          Information to keep
          {!showMetadataOpen && ' (all entries currently have the same details)'}
        </summary>
        {(
          [
            ['title_from', 'Title'],
            ['subtitle_from', 'Artist / edition text'],
            ['identity_from', 'Match'],
            ['domain_from', 'Album information'],
            ['artwork_from', 'Cover'],
          ] as const
        ).map(([field, label]) => (
          <label key={field}>
            {label}
            <select
              aria-label={label}
              value={choices[field] || ''}
              onChange={(event) => change({ ...choices, [field]: event.target.value || null })}
            >
              <option value="">Keep destination value</option>
              {items.map((item, index) => (
                <option key={item.id} value={item.id}>
                  {entryLabel(items, index, coverages)}
                </option>
              ))}
            </select>
          </label>
        ))}
      </details>
      {(showCopyCombine || hasPhysicalDiscs) && (
        <>
          <h3>Copies and disc order</h3>
          <ul>
            <li>
              Combined copies keep the destination copy’s label, condition and purchase details.
            </li>
            <li>Copies on loan can’t be combined.</li>
          </ul>
          {copies
            .filter((copy) => copy.components.length > 0)
            .map((copy) => (
              <section key={copy.id}>
                <h4>
                  {copy.album} · {copy.label}
                </h4>
                <p>
                  {[
                    copySummary(copy),
                    copy.components.length === 1 ? '1 part' : `${copy.components.length} parts`,
                    (copy.loans || []).some((l) => !l.returned_at) ? 'On loan' : '',
                  ]
                    .filter(Boolean)
                    .join(' · ')}
                </p>
                {showCopyCombine && (
                  <label>
                    Copy
                    <select
                      aria-label={`Copy for ${copy.album} · ${copy.label}`}
                      value={copyMap[copy.id] || ''}
                      onChange={(event) => {
                        setCopyMap({ ...copyMap, [copy.id]: event.target.value });
                        setPreview(undefined);
                      }}
                    >
                      <option value="">Keep this copy distinct</option>
                      {copies
                        .filter(
                          (target) =>
                            target.id !== copy.id &&
                            target.components.length > 0 &&
                            !copyMap[target.id],
                        )
                        .map((target) => (
                          <option key={target.id} value={target.id}>
                            Combine with {target.album} · {target.label}
                          </option>
                        ))}
                    </select>
                  </label>
                )}
                {copy.components
                  .filter((component) => component.kind === 'optical_disc')
                  .sort((left, right) => left.position - right.position)
                  .map((component) => (
                    <label key={component.id}>
                      {component.label || 'Disc'} position
                      <input
                        type="number"
                        min="1"
                        max="65535"
                        value={
                          positions[component.id] ??
                          preview?.proposed_disc_positions.find(
                            (p) => p.component_id === component.id,
                          )?.position ??
                          component.position
                        }
                        onChange={(event) => {
                          setPositions({
                            ...positions,
                            [component.id]: Number(event.target.value),
                          });
                          setPreview(undefined);
                        }}
                      />
                    </label>
                  ))}
              </section>
            ))}
        </>
      )}
      {error && (
        <p role="alert" className="notice error">
          {error}
        </p>
      )}
      <button disabled={busy || items.length < 2} onClick={() => void review()}>
        Check the grouping
      </button>
      {preview && (
        <>
          <h3>What will change</h3>
          <p>
            Combines {preview.entries.length} entries, with{' '}
            {preview.physical_copies === 1 ? '1 copy' : `${preview.physical_copies} copies`} between
            them.
          </p>
          {discSummary.previewRows.length > 0 && (
            <ul className="grouping-preview-discs" aria-label="Resulting disc order">
              {discSummary.previewRows.map((row) => {
                const name = row.originLabel || row.source.file_label || row.itemTitle;
                const tracks =
                  row.source.track_count != null
                    ? row.source.track_count === 1
                      ? '1 track'
                      : `${row.source.track_count} tracks`
                    : null;
                return (
                  <li key={row.source.source_representation_id}>
                    <strong>
                      {row.effectivePosition != null
                        ? `Disc ${row.effectivePosition}`
                        : 'Disc unassigned'}
                    </strong>
                    {' — '}
                    {name}
                    {tracks ? ` · ${tracks}` : ''} · {row.statusLabel}
                  </li>
                );
              })}
            </ul>
          )}
          {discSummary.missingPositions.length > 0 && (
            <p className="muted">
              Still missing from this {discSummary.media.length}-disc release:{' '}
              {discSummary.missingPositions.map((position) => `Disc ${position}`).join(', ')}.
            </p>
          )}
          <p>You can undo this until one of these entries changes.</p>
          {preview.conflicts.map((conflict, index) => (
            <p className="notice error" role="alert" key={index}>
              {conflict.message}
            </p>
          ))}
          <button
            disabled={busy || !preview.can_confirm}
            onClick={async () => {
              if (!request) return;
              setBusy(true);
              setError('');
              try {
                const result = await api<components['schemas']['AlbumGroupResult']>(
                  '/album-groups',
                  {
                    method: 'POST',
                    body: JSON.stringify({ preview: request, token: preview.token }),
                    signal: lifetime.current.signal,
                  },
                );
                sessionStorage.removeItem(draftKey);
                onCompleted(result.destination, result);
              } catch (error) {
                setError(requestErrorMessage(error));
                setPreview(undefined);
              } finally {
                setBusy(false);
              }
            }}
          >
            Confirm album grouping
          </button>
        </>
      )}
    </section>
  );
}

// An entry's cover thumbnail, or a plain mark when it has none.
export function Thumbnail({ item }: { item: Item }) {
  const art = item.assets.find((a) => a.id === item.primary_artwork);
  return art ? (
    <img
      loading="lazy"
      src={`/api/v1/collections/${item.collection_id}/assets/${art.id}/thumbnail?revision=${art.revision}`}
      alt={art.alt_text || `${item.title} cover`}
    />
  ) : (
    <span className="care-cover-empty" aria-label="No cover">
      ◇
    </span>
  );
}

// Album grouping on the entry page's Identity tab, for types whose entries
// can be combined into one (the registry's `albumGroups`): the entries the
// server suggests are the same album, with Check the grouping (the same
// screen Review and the Library use) and These are separate, and the undo
// for a grouping this entry already is. With nothing to show it is absent.
// Reading the suggestions reads catalog records only, never file contents.
export function EntryGrouping({
  userId,
  item,
  onChanged,
  onOpenEntry,
  onSessionExpired,
}: {
  userId: string;
  item: Item;
  onChanged: (item: Item) => void;
  onOpenEntry: (item: string) => void;
  onSessionExpired: () => void;
}) {
  const [items, setItems] = useState<Item[]>();
  const [cursor, setCursor] = useState<string | null>(null);
  const [selected, setSelected] = useState<string[]>([]);
  const [checking, setChecking] = useState<Item[]>();
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const [reads, setReads] = useState(0);
  const proposalItems = React.useMemo(() => [item, ...(items || [])], [item, items]);
  const coverages = useMusicCoverages(proposalItems);
  const fail = (e: unknown) => {
    if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
    else setError(requestErrorMessage(e));
  };
  const page = (after?: string | null) =>
    `/items/${encodeURIComponent(item.id)}/album-group-proposals?limit=25${after ? `&cursor=${encodeURIComponent(after)}` : ''}`;
  useEffect(() => {
    const controller = new AbortController();
    setError('');
    api<{ items: Item[]; next_cursor: string | null }>(page(), { signal: controller.signal })
      .then((p) => {
        if (controller.signal.aborted) return;
        setItems(p.items);
        setCursor(p.next_cursor);
        setSelected((v) => v.filter((id) => p.items.some((i) => i.id === id)));
      })
      .catch((e) => {
        if (!controller.signal.aborted) fail(e);
      });
    return () => controller.abort();
  }, [item.id, item.revision, reads]);
  // The entry is read again after a change, so the problem strip and the
  // rest of the page show what is true now.
  async function reload() {
    try {
      onChanged(await api<Item>(`/items/${encodeURIComponent(item.id)}`));
    } catch (e) {
      fail(e);
    }
  }
  async function more() {
    try {
      const p = await api<{ items: Item[]; next_cursor: string | null }>(page(cursor));
      setItems((v) => [
        ...(v || []),
        ...p.items.filter((i) => !v?.some((seen) => seen.id === i.id)),
      ]);
      setCursor(p.next_cursor);
    } catch (e) {
      fail(e);
    }
  }
  // "These are separate": the ticked entries, or with none ticked every one
  // listed, are recorded as different albums, so Review stops suggesting
  // them. Asked first; they can still be grouped by hand later.
  async function keepSeparate() {
    const ids = selected.length ? selected : (items || []).map((i) => i.id);
    if (
      !ids.length ||
      !window.confirm(
        `Keep “${item.title}” separate from ${ids.length === 1 ? 'this entry' : `these ${ids.length} entries`}? Review stops suggesting they’re one album. You can still group them by hand later.`,
      )
    )
      return;
    setBusy(true);
    setError('');
    try {
      const review = await api<components['schemas']['MetadataReviewView']>(
        `/items/${item.id}/metadata`,
      );
      await api(`/items/${item.id}/metadata`, {
        method: 'PUT',
        body: JSON.stringify({
          expected_revision: review.revision,
          change: { change: 'keep_separate', item_ids: ids },
        }),
      });
      setSelected([]);
      setReads((v) => v + 1);
      await reload();
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  }
  const heading = (
    <h4 id="identity-group-heading" tabIndex={-1}>
      Album grouping
    </h4>
  );
  if (checking)
    return (
      <section
        id="fix-group"
        className="identity-section entry-grouping"
        aria-labelledby="identity-group-heading"
      >
        {heading}
        <AlbumGrouping
          items={checking}
          userId={userId}
          cancelLabel="Back to album grouping"
          onCancel={() => setChecking(undefined)}
          onCompleted={(destination) => {
            setChecking(undefined);
            setSelected([]);
            setReads((v) => v + 1);
            if (destination === item.id) void reload();
            else onOpenEntry(destination);
          }}
        />
      </section>
    );
  const proposals = items || [];
  if (!item.merge_group && !proposals.length)
    return error ? (
      <p role="alert" className="notice error">
        Album grouping suggestions could not be loaded. {error}{' '}
        <button type="button" onClick={() => setReads((v) => v + 1)}>
          Retry
        </button>
      </p>
    ) : null;
  const currentDetail = entryDetailLine(item, coverages[item.id]);
  return (
    <section
      id="fix-group"
      className="identity-section entry-grouping"
      aria-labelledby="identity-group-heading"
      aria-busy={busy}
    >
      {heading}
      {error && (
        <p role="alert" className="notice error">
          {error}
        </p>
      )}
      {item.merge_group && (
        <GroupUndo item={item} groupId={item.merge_group} onChanged={() => void reload()} />
      )}
      {proposals.length > 0 && (
        <section aria-label="Album grouping proposals">
          <p className="muted">
            {currentDetail ? (
              <>
                This entry is <strong>{currentDetail}</strong>.{' '}
              </>
            ) : null}
            These entries matched the same album. Tick the ones that belong with this entry and
            choose Check the grouping to combine them into one album that keeps every copy. If they
            are different albums, choose These are separate. If one is the same disc imported twice,
            open it and choose Remove or delete.
          </p>
          {proposals.map((i) => {
            const detail = entryDetailLine(i, coverages[i.id]);
            return (
              <div className="grouping-proposal" key={i.id}>
                <label className="care-row">
                  <input
                    type="checkbox"
                    checked={selected.includes(i.id)}
                    onChange={(e) =>
                      setSelected((v) =>
                        e.target.checked ? [...v, i.id] : v.filter((id) => id !== i.id),
                      )
                    }
                  />
                  <Thumbnail item={i} />
                  <span className="row-text">
                    <strong>{i.title}</strong>
                    {detail && <small className="grouping-entry-detail">{detail}</small>}
                    {i.subtitle && <small>{i.subtitle}</small>}
                  </span>
                </label>
                <button type="button" onClick={() => onOpenEntry(i.id)}>
                  Open
                </button>
              </div>
            );
          })}
          {cursor && (
            <button type="button" onClick={() => void more()}>
              More proposals
            </button>
          )}
          <div className="button-row">
            <button
              type="button"
              disabled={busy || !selected.length || selected.length > 31}
              onClick={() =>
                setChecking([item, ...proposals.filter((i) => selected.includes(i.id))])
              }
            >
              Check the grouping
            </button>
            <button
              type="button"
              disabled={busy || selected.length > 64 || (!selected.length && proposals.length > 64)}
              onClick={() => void keepSeparate()}
            >
              {selected.length || proposals.length === 1
                ? 'These are separate'
                : 'All of these are separate'}
            </button>
          </div>
        </section>
      )}
    </section>
  );
}
