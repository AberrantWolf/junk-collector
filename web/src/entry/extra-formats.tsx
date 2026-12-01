import React, {
  useEffect,
  useRef,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
  retainUnchanged,
} from '@collector/runtime';
import type { components } from '../generated/api';
import {
  conversionProfile,
  preparationQuery,
  type PreparationPreset,
} from '../shared/audio-profiles';
import { bytes } from '../shared/work-progress';
import { importTitles } from '../shared/import-origin';
import {
  activeBatch,
  addable,
  batchFormats,
  lineShown,
  addChoices,
  chosenSources,
  formatKey,
  formatLine,
  latestBatches,
  presetOf,
} from './extra-formats-model';

// "Extra formats" on an entry's Files tab: one line per FLAC or Opus copy the
// server made beside the originals, with Add, Finish and Remove. The
// originals are never listed or touched here. Making a copy runs as
// background work on the server; this only asks for it and shows progress.
// Also used by Settings → Extra formats when a person opens one album. The
// caller names the region (a heading on the Files tab).

type S = components['schemas'];
type Item = S['PresentedItem'];
type Summary = S['SavedFormatSummary'];
type Plan = S['MusicAlbumPreparationPlan'];
type Batch = S['MusicPreparationBatchView'];
type Props = {
  item: Item;
  onChanged: (item: Item) => void;
  onSessionExpired: () => void;
  // The original files chosen for discs that have more than one set, when
  // the caller keeps the choice (Settings remembers it for bulk work).
  sources?: string[];
  onSources?: (sources: string[]) => void;
};

const planQuery = (preset: PreparationPreset) => {
  const query = preparationQuery(preset);
  return query ? `?${query}` : '';
};

export default function ExtraFormats({
  item,
  onChanged,
  onSessionExpired,
  sources,
  onSources,
}: Props) {
  const [formats, setFormats] = useState<Summary[]>([]);
  const [batches, setBatches] = useState<Batch[]>([]);
  const [plans, setPlans] = useState<Record<string, Plan>>({});
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');
  const [busy, setBusy] = useState('');
  const [reload, setReload] = useState(0);
  const [adding, setAdding] = useState<PreparationPreset>();
  // Disc (capture id) → the original files chosen for it.
  const [chosen, setChosen] = useState<Record<string, string>>({});
  const lifecycle = useRef(new AbortController());
  const keys = useRef(new Map<string, string>());
  const wasActive = useRef(false);
  const callbacks = useRef({ onChanged, onSessionExpired, onSources });
  callbacks.current = { onChanged, onSessionExpired, onSources };
  const captureRevisions = item.captures
    .map((capture) => `${capture.id}:${capture.revision}`)
    .join(',');
  function fail(e: unknown) {
    if (isApiRequestError(e) && e.code === 'unauthenticated') callbacks.current.onSessionExpired();
    else setError(requestErrorMessage(e));
  }
  // One receipt per action, reused when the same request is sent again, so a
  // retried click never starts the work twice.
  function receipt(scope: string) {
    const value = keys.current.get(scope) || crypto.randomUUID();
    keys.current.set(scope, value);
    return value;
  }
  useEffect(() => {
    lifecycle.current = new AbortController();
    keys.current.clear();
    setChosen({});
    setAdding(undefined);
    setNotice('');
    return () => lifecycle.current.abort();
  }, [item.id]);
  // A choice kept by the caller wins over this page's own.
  useEffect(() => {
    if (!sources?.length) return;
    setChosen((current) => {
      const next = { ...current };
      for (const plan of Object.values(plans))
        for (const disc of plan.discs) {
          const pick = disc.sources.find((source) =>
            sources.includes(source.source_representation_id),
          );
          if (pick) next[disc.capture_id] = pick.source_representation_id;
        }
      return retainUnchanged(current, next);
    });
  }, [sources?.join(','), plans]);

  const presets = [
    ...new Set([
      ...formats.map((f) => presetOf(f.profile)),
      ...batchFormats(batches).map(presetOf),
      ...(adding ? [adding] : []),
    ]),
  ];
  // Reads catalog records only: the saved copies, the batches and one plan per
  // format. Nothing here opens a file. Polls only while work runs.
  useEffect(() => {
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    async function load() {
      try {
        const [page, nextBatches] = await Promise.all([
          api<S['SavedFormatsPage']>(
            `/saved-formats?item_id=${encodeURIComponent(item.id)}&limit=1`,
            { signal: controller.signal, operation: 'Read extra formats' },
          ),
          api<Batch[]>(`/items/${item.id}/music-preparation-batches`, {
            signal: controller.signal,
            operation: 'Read extra format work',
          }),
        ]);
        const nextFormats = page.items.find((album) => album.item_id === item.id)?.formats ?? [];
        const wanted = [
          ...new Set([
            ...nextFormats.map((f) => presetOf(f.profile)),
            ...batchFormats(nextBatches).map(presetOf),
            ...(adding ? [adding] : []),
          ]),
        ];
        const nextPlans = Object.fromEntries(
          await Promise.all(
            wanted.map(
              async (preset) =>
                [
                  preset === 'flac' ? 'flac' : `opus:${preset}`,
                  await api<Plan>(`/items/${item.id}/music-preparation-plan${planQuery(preset)}`, {
                    signal: controller.signal,
                    operation: 'Read what an extra format covers',
                  }),
                ] as const,
            ),
          ),
        );
        if (controller.signal.aborted) return;
        setFormats((current) => retainUnchanged(current, nextFormats));
        setBatches((current) => retainUnchanged(current, nextBatches));
        setPlans((current) => retainUnchanged(current, nextPlans));
        setLoaded(true);
        setError('');
        const active =
          nextBatches.some(activeBatch) ||
          Object.values(nextPlans).some((plan) =>
            plan.discs.some((disc) => disc.sources.some((source) => source.preparing > 0)),
          );
        // Finished work changed the entry's files: hand the parent the new entry.
        if (wasActive.current && !active) {
          const saved = await api<Item>(`/items/${item.id}`, { signal: controller.signal });
          if (!controller.signal.aborted) callbacks.current.onChanged(saved);
        }
        wasActive.current = active;
        if (active) timer = setTimeout(load, 1500);
      } catch (e) {
        if (!controller.signal.aborted) {
          fail(e);
          setLoaded(true);
        }
      }
    }
    void load();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [item.id, captureRevisions, reload, adding]);

  const latest = latestBatches(batches);
  const lines = presets
    .map((preset) => {
      const profile = conversionProfile(preset);
      const key = formatKey(profile);
      return {
        preset,
        profile,
        line: formatLine(
          profile,
          formats.find((f) => formatKey(f.profile) === key),
          plans[key],
          latest.get(key),
          chosen,
        ),
        plan: plans[key],
      };
    })
    .sort((a, b) => a.line.key.localeCompare(b.line.key));
  const existing = new Set(
    lines
      .filter(({ line, preset }) => preset !== adding || lineShown(line))
      .map(({ line }) => line.key),
  );
  const choices = addChoices(existing);
  const addPlan = adding ? plans[adding === 'flac' ? 'flac' : `opus:${adding}`] : undefined;
  // Discs with several sets of original files and no choice yet, across the
  // plans on screen. Each is asked once.
  const undecided = [
    ...new Map(
      Object.values(plans)
        .flatMap((plan) => chosenSources(plan, chosen).undecided)
        .map((disc) => [disc.capture_id, disc]),
    ).values(),
  ];

  function choose(capture: string, source: string) {
    setChosen((current) => {
      const next = { ...current, [capture]: source };
      callbacks.current.onSources?.(Object.values(next));
      return next;
    });
  }
  async function make(preset: PreparationPreset, plan: Plan | undefined) {
    if (!plan) return;
    const { sources, undecided } = chosenSources(plan, chosen);
    if (undecided.length) {
      setError('Choose which original files to use for each disc first.');
      return;
    }
    const profile = conversionProfile(preset);
    const scope = `make:${formatKey(profile)}:${[...sources].sort().join(',')}`;
    const signal = lifecycle.current.signal;
    setBusy(scope);
    setError('');
    setNotice('');
    try {
      const batch = await api<Batch>(`/items/${item.id}/music-preparation-batches`, {
        method: 'POST',
        signal,
        headers: { 'Idempotency-Key': receipt(scope) },
        body: JSON.stringify({ profile, source_representation_ids: sources }),
      });
      if (signal.aborted) return;
      keys.current.delete(scope);
      setBatches((current) => [
        batch,
        ...current.filter((value) => value.batch_id !== batch.batch_id),
      ]);
      setAdding(undefined);
      setReload((v) => v + 1);
    } catch (e) {
      if (!signal.aborted) fail(e);
    } finally {
      if (!signal.aborted) setBusy('');
    }
  }
  async function batchAction(batch: Batch, action: 'cancel' | 'retry') {
    const scope = `${batch.batch_id}:${action}`;
    const signal = lifecycle.current.signal;
    setBusy(scope);
    setError('');
    setNotice('');
    try {
      const next = await api<Batch>(`/music-preparation-batches/${batch.batch_id}/${action}`, {
        method: 'POST',
        signal,
        headers: { 'Idempotency-Key': receipt(scope) },
      });
      if (signal.aborted) return;
      keys.current.delete(scope);
      setBatches((current) =>
        current.map((value) => (value.batch_id === next.batch_id ? next : value)),
      );
      setReload((v) => v + 1);
    } catch (e) {
      if (!signal.aborted) fail(e);
    } finally {
      if (!signal.aborted) setBusy('');
    }
  }
  async function remove(summary: Summary, label: string) {
    if (
      !window.confirm(
        `Remove the ${label} extra format of “${item.title}” (${bytes(summary.bytes)})?\n\nIts files are deleted to free the space. The originals stay, the tracks play from them, and the extra format can be made again later.`,
      )
    )
      return;
    const signal = lifecycle.current.signal;
    setBusy(`remove:${formatKey(summary.profile)}`);
    setError('');
    setNotice('');
    let freed = 0;
    try {
      for (const capture of summary.captures) {
        const scope = `remove:${capture.capture_id}:${capture.revision}:${formatKey(summary.profile)}`;
        const result = await api<S['SavedFormatRemoval']>(
          `/items/${item.id}/saved-formats/remove`,
          {
            method: 'POST',
            signal,
            headers: { 'Idempotency-Key': receipt(scope) },
            body: JSON.stringify({
              capture_id: capture.capture_id,
              expected_revision: capture.revision,
              profile: summary.profile,
            }),
          },
        );
        keys.current.delete(scope);
        freed += result.freed_bytes;
      }
      if (signal.aborted) return;
      setNotice(`Removed the ${label} extra format and freed ${bytes(freed)}.`);
      const saved = await api<Item>(`/items/${item.id}`, { signal });
      if (!signal.aborted) callbacks.current.onChanged(saved);
    } catch (e) {
      if (!signal.aborted) {
        fail(e);
        if (freed)
          setNotice(
            `Part of the ${label} extra format was removed (${bytes(freed)} freed) before the error.`,
          );
      }
    } finally {
      if (!signal.aborted) {
        setBusy('');
        setReload((v) => v + 1);
      }
    }
  }

  return (
    <div className="extra-formats" aria-busy={!!busy}>
      <p className="muted">
        Copies made beside the originals, for other players or smaller downloads. Every track plays
        without them.
      </p>
      {!loaded && <p role="status">Loading extra formats…</p>}
      {error && (
        <p role="alert" className="notice error">
          {error}{' '}
          <button
            type="button"
            onClick={() => {
              setError('');
              setReload((v) => v + 1);
            }}
          >
            Try again
          </button>
        </p>
      )}
      {notice && (
        <p role="status" className="notice">
          {notice}
        </p>
      )}
      {undecided.length > 0 && (
        <fieldset className="extra-format-sources">
          <legend>Which original files to use</legend>
          {undecided.map((disc, index) => (
            <div key={disc.capture_id}>
              <p>{disc.message || 'This disc has more than one set of original files.'}</p>
              {disc.sources.map((source, sourceIndex) => (
                <label key={source.source_representation_id}>
                  <input
                    type="radio"
                    name={`extra-format-source-${index}`}
                    checked={chosen[disc.capture_id] === source.source_representation_id}
                    onChange={() => choose(disc.capture_id, source.source_representation_id)}
                  />{' '}
                  {sourceLabel(item, source.source_representation_id, sourceIndex)} ·{' '}
                  {source.track_count} {source.track_count === 1 ? 'track' : 'tracks'}
                </label>
              ))}
            </div>
          ))}
        </fieldset>
      )}
      {loaded && !lines.some(({ line }) => lineShown(line)) && !adding && (
        <p>No extra formats yet.</p>
      )}
      <ul className="extra-format-lines">
        {lines
          .filter(({ preset, line }) => preset !== adding || lineShown(line))
          .map(({ preset, line, plan }) => {
            const summary = formats.find((f) => formatKey(f.profile) === line.key);
            const batch = latest.get(line.key);
            return (
              <li className="extra-format-line" key={line.key} aria-label={line.label}>
                <span className="extra-format-name">
                  <strong>{line.label}</strong>
                  <small>
                    {line.making
                      ? `Making ${line.making.done} of ${line.making.of} tracks…`
                      : line.made !== null && line.total
                        ? `${line.made} of ${line.total} ${line.total === 1 ? 'track' : 'tracks'}`
                        : summary
                          ? `${summary.tracks} ${summary.tracks === 1 ? 'track' : 'tracks'}`
                          : ''}
                    {summary ? ` · ${bytes(line.bytes)}` : ''}
                    {line.failed > 0 ? ` · ${line.failed} failed` : ''}
                    {line.stopped > 0 ? ` · ${line.stopped} stopped` : ''}
                  </small>
                </span>
                <span className="button-row">
                  {line.canFinish && (
                    <button type="button" disabled={!!busy} onClick={() => void make(preset, plan)}>
                      Finish
                    </button>
                  )}
                  {line.canRetry && batch && (
                    <button
                      type="button"
                      disabled={!!busy}
                      onClick={() => void batchAction(batch, 'retry')}
                    >
                      Retry unfinished tracks
                    </button>
                  )}
                  {line.canCancel && batch && (
                    <button
                      type="button"
                      disabled={!!busy}
                      onClick={() => void batchAction(batch, 'cancel')}
                    >
                      Stop
                    </button>
                  )}
                  {line.canRemove && summary && (
                    <button
                      type="button"
                      disabled={!!busy || !!line.making}
                      onClick={() => void remove(summary, line.label)}
                    >
                      Remove
                    </button>
                  )}
                </span>
                {line.unavailable.length > 0 && !line.making && (
                  <ul
                    className="extra-format-unavailable"
                    aria-label={`Tracks that can’t be made in ${line.label}`}
                  >
                    {line.unavailable.map((group) => (
                      <li key={group.reason}>
                        <small>
                          {group.tracks.length === 1
                            ? `Track ${group.tracks[0]} can’t be made`
                            : `Tracks ${group.tracks.join(', ')} can’t be made`}
                          . {group.reason}
                        </small>
                      </li>
                    ))}
                  </ul>
                )}
                {line.admissionError && (
                  <p className="notice" role="note">
                    {line.admissionError}
                  </p>
                )}
                {line.failed > 0 && batch && (
                  <details className="extra-format-failures">
                    <summary>Why tracks failed</summary>
                    {batch.members
                      .filter((member) => member.state === 'failed')
                      .map((member) => (
                        <p key={member.member_id}>
                          <strong>
                            {member.track_position}. {member.title}
                          </strong>
                          {member.error && <small> {member.error}</small>}
                        </p>
                      ))}
                  </details>
                )}
              </li>
            );
          })}
      </ul>
      {choices.length > 0 && (
        <div className="extra-format-add">
          <label>
            Add a format
            <select
              aria-label="Add a format"
              value={adding ?? ''}
              disabled={!!busy}
              onChange={(event) =>
                setAdding((event.target.value || undefined) as PreparationPreset | undefined)
              }
            >
              <option value="">Choose…</option>
              {choices.map((choice) => (
                <option key={choice.preset} value={choice.preset}>
                  {choice.label}
                </option>
              ))}
            </select>
          </label>
          {adding && (
            <button
              type="button"
              className="primary"
              disabled={!!busy || !addPlan || !addPlan.can_submit || !addable(addPlan, chosen)}
              onClick={() => void make(adding, addPlan)}
            >
              {addPlan ? 'Add' : 'Checking…'}
            </button>
          )}
          {adding &&
            addPlan &&
            (!addPlan.can_submit ? (
              <p className="notice" role="note">
                {addPlan.blockers.join(' ') || 'This format can’t be made for these files.'}
              </p>
            ) : (
              !addable(addPlan, chosen) &&
              !undecided.length && (
                <p className="notice" role="note">
                  Nothing to make: every track is already in this format
                  {adding === 'flac' ? ', because the originals are FLAC' : ''}.
                </p>
              )
            ))}
        </div>
      )}
    </div>
  );
}

// A set of original files, named by its import the way Files and Copies
// name it, then by its first file.
function sourceLabel(item: Item, id: string, index: number) {
  const capture = item.captures.find((c) => c.representations.some((r) => r.id === id));
  const files = capture?.representations.find((r) => r.id === id)?.files || [];
  const title = capture && importTitles(item.captures).get(capture.id);
  if (!title) return `Set ${index + 1}`;
  return files.length
    ? `${title}: ${files[0].name}${files.length > 1 ? ` and ${files.length - 1} more` : ''}`
    : title;
}
