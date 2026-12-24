import React, {
  useEffect,
  useRef,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
} from '@collector/runtime';
import type { components } from '../generated/api';
import { groupDiscs, discTitle, importNote, trackKey, type DiscGroup } from './music-tracks';
import {
  object,
  savedTrackChanges,
  applyTrackChanges,
  trackForm,
  formChange,
  numberProblem,
  applyDiscAssignments,
  albumCopies,
  formatChoices,
  rowsAsForm,
  pickCopy,
  pickFormat,
  shownCopy,
  versionKey,
  type Versions,
  type TrackForm,
  type TrackChange,
  type Saved,
} from './track-edits';

// Curator parts for the Overview tab, loaded from curation.js. Owned by
// chunk E1. Its one editing part is the "Edit tracks" form below, which the
// track list mounts when its switch is on.

type Item = components['schemas']['PresentedItem'];
type Availability = components['schemas']['MusicTrackAvailability'];
type Coverage = components['schemas']['MusicAlbumCoverage'];
type Review = components['schemas']['MetadataReviewView'];
type Props = {
  item: Item;
  rows: Availability[];
  coverage?: Coverage;
  // Whether the form holds changes not yet saved.
  onDirty: (dirty: boolean) => void;
  onCancel: () => void;
  // After Save: the saved entry and a sentence to show. The form closes.
  onSaved: (item: Item, text: string) => void;
  onSessionExpired: () => void;
};

// "Edit tracks": track titles, numbers and disc numbers, which album disc
// each CD import is, and which version of a track plays in the album. One
// Save writes every change; only fields the person changed are written, so
// an automatic title or disc number is never pinned by accident. The
// album-wide choices ("Plays from", "Album uses") are shortcuts that set
// each track's "In the album" in the form: Save writes them with the rest,
// and Cancel drops them.
export function TrackEditor({
  item,
  rows,
  coverage,
  onDirty,
  onCancel,
  onSaved,
  onSessionExpired,
}: Props) {
  const [review, setReview] = useState<Review>();
  const [error, setError] = useState('');
  const [retry, setRetry] = useState(0);
  const [busy, setBusy] = useState(false);
  // What each track showed when the form opened, and what it holds now.
  const [opened, setOpened] = useState<Record<string, TrackForm>>({});
  const [form, setForm] = useState<Record<string, TrackForm>>({});
  const [discs, setDiscs] = useState<Record<string, string>>({});
  // Discs whose tracks get a disc field each. Usually one number covers a
  // whole import; tracks that disagree always show their own.
  const [perTrack, setPerTrack] = useState<Set<string>>(new Set());
  const requests = useRef(new AbortController());
  useEffect(() => () => requests.current.abort(), []);
  function fail(value: unknown) {
    if (isApiRequestError(value) && value.code === 'unauthenticated') onSessionExpired();
    else
      setError(
        requestErrorMessage(
          value,
          'You can no longer edit this entry.',
          'You can no longer edit this entry.',
        ),
      );
  }
  useEffect(() => {
    const controller = new AbortController();
    setError('');
    api<Review>(`/items/${item.id}/metadata`, { signal: controller.signal })
      .then((value) => {
        if (!controller.signal.aborted) setReview(value);
      })
      .catch((value) => {
        if (!controller.signal.aborted) fail(value);
      });
    return () => controller.abort();
  }, [item.id, retry]);
  const saved = React.useMemo(
    () => savedTrackChanges(review?.authority.domain_overrides?.payload),
    [review],
  );
  const releaseLayout = React.useMemo(() => {
    if (!coverage?.release_id || !review) return undefined;
    const active = review.display.candidate ?? review.authority.selected_candidate;
    if (active) {
      const matched = review.candidates.find(
        (candidate) =>
          candidate.identity.provider === active.provider &&
          candidate.identity.provider_record_id === active.provider_record_id &&
          candidate.identity.provider_record_version === active.provider_record_version &&
          candidate.identity.provider_record_id === coverage.release_id &&
          candidate.music_layout,
      );
      if (matched?.music_layout) return matched.music_layout;
    }
    return review.candidates.find(
      (candidate) =>
        candidate.current &&
        candidate.identity.provider_record_id === coverage.release_id &&
        candidate.music_layout,
    )?.music_layout;
  }, [coverage?.release_id, review]);
  const groups = React.useMemo(
    () =>
      groupDiscs(
        rows.filter((row) => row.album_selection !== 'excluded'),
        coverage,
      ),
    [rows, coverage],
  );
  const others = React.useMemo(
    () =>
      groupDiscs(
        rows.filter((row) => row.album_selection === 'excluded'),
        coverage,
      ),
    [rows, coverage],
  );
  // A track first seen after the form opened (the list refreshes while it is
  // open) starts from what it shows now.
  const start = (row: Availability) => opened[trackKey(row)] ?? trackForm(row, saved);
  const value = (row: Availability) => form[trackKey(row)] ?? start(row);
  useEffect(() => {
    if (!review) return;
    setOpened((current) => {
      const next = { ...current };
      for (const row of rows) {
        const key = trackKey(row);
        if (!next[key]) next[key] = trackForm(row, saved);
      }
      return next;
    });
  }, [review, rows]);
  const releaseDiscs =
    coverage?.release_id &&
    (coverage.media.length > 1 ||
      coverage.sources.some((source) => source.assigned_medium_position != null))
      ? [...coverage.media].sort((a, b) => a.position - b.position)
      : [];
  const openedDisc = (source: string) =>
    String(
      coverage?.sources.find((value) => value.source_representation_id === source)
        ?.assigned_medium_position ?? '',
    );
  const trackChanges = (): TrackChange[] =>
    [...groups, ...others]
      .flatMap(([, tracks]) => tracks.map((group) => group[0]))
      .flatMap((row) => {
        const change = formChange(
          row.source_representation_id,
          row.track_position,
          start(row),
          value(row),
        );
        return change ? [change] : [];
      });
  const discChanges = () =>
    Object.entries(discs)
      .filter(([source, position]) => position !== openedDisc(source))
      .map(([source, position]) => ({ source, position: position ? Number(position) : null }));
  const changes = review ? trackChanges() : [];
  const discChanged = discChanges();
  const dirty = changes.length > 0 || discChanged.length > 0;
  const invalid = Object.values(form).some(
    (track) => numberProblem(track.disc) || numberProblem(track.number),
  );
  useEffect(() => {
    onDirty(dirty);
  }, [dirty]);
  // Offer the version choice only where there is one to make: some track has
  // another version, or a choice was saved before.
  const versions =
    rows.some((row) => row.album_selection !== 'included') ||
    saved.some((row) => row.album_selected != null);
  // "Plays from" and "Album uses" show what the form holds now: they are
  // worked out from each track's "In the album", not from the last pick.
  const trackRows = [...groups, ...others].flatMap(([, tracks]) => tracks.map((group) => group[0]));
  const openedVersions: Versions = {};
  const nowVersions: Versions = {};
  for (const row of trackRows) {
    const key = versionKey(row.source_representation_id, row.track_position);
    openedVersions[key] = start(row).album;
    nowVersions[key] = value(row).album;
  }
  const formRows = rowsAsForm(rows, openedVersions, nowVersions);
  const copies = albumCopies(formRows, (source) => {
    const row = rows.find((value) => value.source_representation_id === source);
    return row ? importNote(item, row) : 'Saved files';
  });
  const currentCopy = shownCopy(copies);
  const formats = formatChoices(formRows);

  // Saves a change to the entry's track choices. It reads the saved choices
  // again first, so a change made elsewhere since the form opened is kept.
  async function write(change: (payload: Saved) => Saved) {
    const signal = requests.current.signal;
    const fresh = await api<Review>(`/items/${item.id}/metadata`, { signal });
    const previous = fresh.authority.domain_overrides;
    const payload = object(previous?.payload);
    const next = await api<Review>(`/items/${item.id}/metadata`, {
      method: 'PUT',
      signal,
      body: JSON.stringify({
        expected_revision: fresh.revision,
        change: {
          change: 'set_domain_overrides',
          overrides: {
            module: item.domain.module,
            schema_version: previous?.schema_version ?? item.domain.schema_version,
            payload: change(payload),
          },
        },
      }),
    });
    if (!signal.aborted) setReview(next);
    return api<Item>(`/items/${item.id}`, { signal });
  }
  async function save(event: React.FormEvent) {
    event.preventDefault();
    if (!dirty || invalid || busy) return;
    setBusy(true);
    setError('');
    try {
      const tracks = changes;
      const assignments = discChanged;
      const next = await write((payload) => ({
        ...payload,
        ...(tracks.length
          ? { track_overrides: applyTrackChanges(savedTrackChanges(payload), tracks) }
          : {}),
        ...(assignments.length && coverage?.release_id
          ? {
              disc_assignments: applyDiscAssignments(
                payload.disc_assignments,
                coverage.release_id,
                assignments,
              ),
            }
          : {}),
      }));
      if (!requests.current.signal.aborted) onSaved(next, 'Track changes saved.');
    } catch (value) {
      if (!requests.current.signal.aborted) {
        fail(value);
        setBusy(false);
      }
    }
  }
  // Puts an album-wide pick into the form's "In the album" values.
  function setVersions(next: Versions) {
    setForm((current) => {
      const form = { ...current };
      for (const row of trackRows) {
        const key = versionKey(row.source_representation_id, row.track_position);
        if (next[key] === undefined || next[key] === nowVersions[key]) continue;
        form[trackKey(row)] = { ...(form[trackKey(row)] ?? start(row)), album: next[key] };
      }
      return form;
    });
  }
  // Which copies exist and which the server uses is read fresh: the shown
  // list can lag a moment behind the last save.
  async function chooseCopy(key: string) {
    setBusy(true);
    setError('');
    try {
      const fresh = await api<Availability[]>(`/items/${item.id}/music-tracks`, {
        signal: requests.current.signal,
      });
      setVersions(pickCopy(fresh, openedVersions, nowVersions, key));
    } catch (value) {
      if (!requests.current.signal.aborted) fail(value);
    } finally {
      if (!requests.current.signal.aborted) setBusy(false);
    }
  }
  const chooseFormat = (source: string, codec: string) =>
    setVersions(pickFormat(rows, nowVersions, source, codec));

  const set = (row: Availability, patch: Partial<TrackForm>) =>
    setForm((current) => ({ ...current, [trackKey(row)]: { ...value(row), ...patch } }));
  if (!review)
    return error ? (
      <p role="alert" className="notice error">
        {error}{' '}
        <button type="button" onClick={() => setRetry((v) => v + 1)}>
          Retry
        </button>
      </p>
    ) : (
      <p role="status">Loading track choices…</p>
    );
  const hasManualTitle = (row: Availability) =>
    saved.some(
      (entry) =>
        entry.source_representation_id === row.source_representation_id &&
        Number(entry.track_position) === row.track_position &&
        typeof entry.title === 'string' &&
        entry.title.trim() !== '',
    );
  const discGroup = (disc: DiscGroup, index: number, other: boolean) => {
    const [key, tracks] = disc;
    const first = tracks[0][0];
    const title = other
      ? `Not part of the album${others.length > 1 ? ` (${index + 1})` : ''}`
      : discTitle(coverage, disc, index);
    // A CD import's disc is which disc of the chosen release it is; files say
    // their disc on each track.
    const cdImport = first.is_disc_track;
    const fileDiscs = tracks.map((group) => value(group[0]).disc.trim());
    const sameDisc = fileDiscs.every((disc) => disc === fileDiscs[0]) ? fileDiscs[0] : '';
    const source = first.source_representation_id;
    const sourceCoverage = coverage?.sources.find(
      (item) => item.source_representation_id === source,
    );
    const selectedDiscValue = discs[source] ?? openedDisc(source);
    const selectedDiscNum = selectedDiscValue ? Number(selectedDiscValue) : null;
    const targetMedium =
      selectedDiscNum != null
        ? releaseDiscs.find((medium) => medium.position === selectedDiscNum)
        : undefined;
    const cdTrackCount = sourceCoverage?.track_count ?? tracks.length;
    const recordedId = sourceCoverage?.recorded_disc_id;
    const discIdConflict =
      targetMedium != null &&
      !!recordedId &&
      !targetMedium.registered_disc_ids.includes(recordedId) &&
      releaseDiscs.some((medium) => medium.registered_disc_ids.includes(recordedId));
    const layoutDisc =
      selectedDiscNum != null
        ? releaseLayout?.discs.find((medium) => medium.position === selectedDiscNum)
        : undefined;
    const countMismatch = targetMedium != null && targetMedium.track_count !== cdTrackCount;
    const positionMismatch =
      layoutDisc != null &&
      tracks.some(
        (group) => !layoutDisc.tracks.some((track) => track.position === group[0].track_position),
      );
    const previewDisc =
      selectedDiscNum != null &&
      !discIdConflict &&
      !countMismatch &&
      !positionMismatch &&
      selectedDiscNum !== sourceCoverage?.medium_position
        ? layoutDisc
        : undefined;
    const previewByPosition = previewDisc
      ? new Map(previewDisc.tracks.map((track) => [track.position, track.title]))
      : undefined;
    const previewTracks = previewByPosition
      ? tracks
          .map((group) => group[0])
          .filter((row) => !hasManualTitle(row) && previewByPosition.has(row.track_position))
      : [];
    const trackDiscs = !cdImport && (new Set(fileDiscs).size > 1 || perTrack.has(key));
    return (
      <fieldset className="track-edit-disc" key={key} disabled={busy}>
        <legend>{title}</legend>
        <p className="playback-source">{importNote(item, first)}</p>
        {!other && cdImport && releaseDiscs.length > 0 && (
          <>
            <label className="track-edit-wide">
              Album disc
              <select
                aria-label={`Album disc for ${title}`}
                value={selectedDiscValue}
                onChange={(event) =>
                  setDiscs((current) => ({ ...current, [source]: event.target.value }))
                }
              >
                <option value="">Worked out from the disc ID</option>
                {releaseDiscs.map((medium) => (
                  <option key={medium.position} value={medium.position}>
                    Disc {medium.position} · {medium.track_count} tracks
                  </option>
                ))}
              </select>
            </label>
            {selectedDiscValue === '' &&
              sourceCoverage &&
              sourceCoverage.medium_position == null && (
                <p className="track-edit-disc-note muted">
                  {sourceCoverage.match_state === 'no_layout'
                    ? 'The CD’s track layout isn’t recorded yet, so it can’t be matched to a release disc.'
                    : sourceCoverage.match_state === 'disc_id_not_listed'
                      ? 'This CD’s disc ID isn’t listed on the chosen release, so track names aren’t applied yet. Choose its disc above and save.'
                      : sourceCoverage.match_state === 'ambiguous_disc_id'
                        ? 'This CD’s disc ID matches more than one disc on the chosen release. Choose its disc above and save.'
                        : sourceCoverage.match_state === 'track_layout_mismatch'
                          ? 'This CD’s tracks don’t match that disc on the chosen release, so track names aren’t applied.'
                          : 'This CD isn’t matched to a disc of the chosen release yet, so track names aren’t applied. Choose its disc above and save.'}
                </p>
              )}
            {discIdConflict && (
              <p className="track-edit-disc-note error" role="status">
                This CD’s disc ID belongs to a different disc on this release — track names won’t be
                applied.
              </p>
            )}
            {!discIdConflict && (countMismatch || positionMismatch) && targetMedium && (
              <p className="track-edit-disc-note error" role="status">
                {countMismatch
                  ? `This CD has ${cdTrackCount} ${cdTrackCount === 1 ? 'track' : 'tracks'}, but Disc ${targetMedium.position} of this release has ${targetMedium.track_count} — track names won’t be applied.`
                  : `This CD’s track numbers don’t match Disc ${targetMedium.position} of this release — track names won’t be applied.`}
              </p>
            )}
            {previewDisc && previewTracks.length > 0 && (
              <p className="track-edit-disc-note muted" role="status">
                Saving will apply {previewTracks.length} track{' '}
                {previewTracks.length === 1 ? 'name' : 'names'} from Disc {previewDisc.position}{' '}
                (e.g. {previewTracks[0].track_position}.{' '}
                {previewByPosition!.get(previewTracks[0].track_position)}).
              </p>
            )}
          </>
        )}
        {!other &&
          cdImport &&
          !releaseDiscs.length &&
          groups.filter(([, value]) => value[0][0].is_disc_track).length > 1 &&
          index === 0 && (
            <p className="muted">
              CD discs are numbered from the album’s release. Choose the release on the Identity
              tab.
            </p>
          )}
        {!other && !cdImport && (
          <label className="track-edit-wide">
            Disc number for every track here
            <input
              inputMode="numeric"
              aria-label={`Disc number for every track of ${title}`}
              aria-invalid={numberProblem(sameDisc)}
              value={sameDisc}
              placeholder={fileDiscs.some(Boolean) ? 'Mixed' : 'Automatic'}
              onChange={(event) =>
                setForm((current) => {
                  const next = { ...current };
                  for (const group of tracks)
                    next[trackKey(group[0])] = { ...value(group[0]), disc: event.target.value };
                  return next;
                })
              }
            />
            {!trackDiscs && (
              <button
                type="button"
                onClick={() => setPerTrack((current) => new Set(current).add(key))}
              >
                Set it track by track
              </button>
            )}
          </label>
        )}
        <div
          className={`track-edit-rows${versions ? ' with-version' : ''}${trackDiscs ? ' with-disc' : ''}`}
        >
          <div className="track-edit-head" aria-hidden="true">
            <span>No.</span>
            <span>Title</span>
            {trackDiscs && <span>Disc</span>}
            {versions && <span>In the album</span>}
          </div>
          {tracks.map((group) => {
            const row = group[0];
            const now = value(row);
            const name = `track ${start(row).number || row.track_position} of ${title}`;
            return (
              <div
                className="track-edit-row"
                key={trackKey(row)}
                data-track-position={row.track_position}
              >
                <label>
                  <span className="field-name">No.</span>
                  <input
                    inputMode="numeric"
                    aria-label={`Number of ${name}`}
                    aria-invalid={numberProblem(now.number)}
                    value={now.number}
                    onChange={(event) => set(row, { number: event.target.value })}
                  />
                </label>
                <label>
                  <span className="field-name">Title</span>
                  <input
                    maxLength={4096}
                    aria-label={`Title of ${name}`}
                    value={now.title}
                    placeholder="Automatic"
                    onChange={(event) => set(row, { title: event.target.value })}
                  />
                  {!hasManualTitle(row) &&
                    previewByPosition?.get(row.track_position) &&
                    previewByPosition.get(row.track_position) !== now.title.trim() &&
                    now.title.trim() === start(row).title.trim() && (
                      <small className="track-edit-preview">
                        Will become: {previewByPosition.get(row.track_position)}
                      </small>
                    )}
                </label>
                {trackDiscs && (
                  <label>
                    <span className="field-name">Disc</span>
                    <input
                      inputMode="numeric"
                      aria-label={`Disc of ${name}`}
                      aria-invalid={numberProblem(now.disc)}
                      value={now.disc}
                      placeholder="Automatic"
                      onChange={(event) => set(row, { disc: event.target.value })}
                    />
                  </label>
                )}
                {versions && (
                  <label>
                    <span className="field-name">In the album</span>
                    <select
                      aria-label={`In the album: ${name}`}
                      value={now.album}
                      onChange={(event) =>
                        set(row, { album: event.target.value as TrackForm['album'] })
                      }
                    >
                      <option value="auto">
                        {row.album_selection === 'needs_review' ? 'Choose one…' : 'Automatic'}
                      </option>
                      <option value="include">Play this version</option>
                      <option value="exclude">Leave this version out</option>
                    </select>
                  </label>
                )}
              </div>
            );
          })}
        </div>
      </fieldset>
    );
  };
  return (
    <form
      className="track-editor"
      aria-label="Edit tracks"
      data-unsaved={dirty}
      onSubmit={(event) => void save(event)}
    >
      {(copies.length > 0 || formats.length > 0) && (
        <fieldset className="track-edit-album" disabled={busy}>
          <legend>Which version plays</legend>
          <p className="muted">These set “In the album” for each track below.</p>
          {copies.length > 0 && (
            <div className="album-format-choice">
              <label>
                Plays from
                <select
                  aria-label="Plays from"
                  value={currentCopy}
                  onChange={(event) => void chooseCopy(event.target.value)}
                >
                  <option value="">Every copy</option>
                  {currentCopy === 'mixed' && (
                    <option value="mixed" disabled>
                      Mixed
                    </option>
                  )}
                  {copies.map((copy) => (
                    <option key={copy.key} value={copy.key}>
                      {copy.label}
                    </option>
                  ))}
                </select>
              </label>
              {currentCopy && (
                <button type="button" onClick={() => void chooseCopy('')}>
                  Use every copy
                </button>
              )}
              <small className="muted">
                This album holds more than one copy. The others stay saved and are listed as not
                part of the album.
              </small>
            </div>
          )}
          {formats.map((choice) => (
            <div className="album-format-choice" key={choice.source}>
              <label>
                {formats.length > 1 ? `Album uses (${choice.label})` : 'Album uses'}
                <select
                  aria-label={formats.length > 1 ? `Album uses (${choice.label})` : 'Album uses'}
                  value={choice.current}
                  onChange={(event) => chooseFormat(choice.source, event.target.value)}
                >
                  {!choice.current && <option value="">Mixed or automatic</option>}
                  {choice.codecs.map((codec) => (
                    <option key={codec} value={codec}>
                      {codec.toUpperCase()} files
                    </option>
                  ))}
                </select>
              </label>
              {choice.current && (
                <button type="button" onClick={() => chooseFormat(choice.source, '')}>
                  Use best quality automatically
                </button>
              )}
            </div>
          ))}
        </fieldset>
      )}
      <p className="muted">
        Leave a title empty to use the name from the match or the file’s tags.
      </p>
      {groups.map((disc, index) => discGroup(disc, index, false))}
      {others.length > 0 && <>{others.map((disc, index) => discGroup(disc, index, true))}</>}
      {invalid && (
        <p role="alert" className="error">
          Track and disc numbers are whole numbers from 1 to 65535.
        </p>
      )}
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      <div className="track-edit-actions">
        <button className="primary" disabled={busy || !dirty || invalid}>
          {busy ? 'Saving…' : 'Save tracks'}
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() => {
            if (!dirty || window.confirm('Discard your track changes?')) onCancel();
          }}
        >
          Cancel
        </button>
      </div>
    </form>
  );
}
