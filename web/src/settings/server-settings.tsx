import React, {
  useEffect,
  useState,
  useRef,
  api,
  requestErrorMessage,
  isApiRequestError,
} from '@collector/runtime';
import type { components } from '../generated/api';
import type { ServerSectionProps } from './server-accounts';
type S = components['schemas'];
type Settings = S['ServerSettingsView'];
type FileSettings = S['ServerFileSettings'];

// Settings → Server: Network and certificate, Performance, Backups and the
// read-only Server file settings. Owned by chunk S4; ships in
// administration.js. Changes made on these pages apply at once; anything
// from the server file needs a restart, and the page says which is which.

const fileSection = 'server-file';

// /admin/settings, read once per section.
function useServerSettings(onSessionExpired: () => void) {
  const [settings, setSettings] = useState<Settings>();
  const [error, setError] = useState('');
  const [tick, setTick] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    setError('');
    void api<Settings>('/admin/settings', { signal: controller.signal })
      .then((value) => {
        if (!controller.signal.aborted) setSettings(value);
      })
      .catch((caught) => {
        if (controller.signal.aborted) return;
        if (isApiRequestError(caught) && caught.code === 'unauthenticated') onSessionExpired();
        else setError(requestErrorMessage(caught, 'This needs a server administrator.'));
      });
    return () => controller.abort();
  }, [tick]);
  return { settings, error, retry: () => setTick((value) => value + 1) };
}
function Loading({ error, retry }: { error: string; retry: () => void }) {
  return error ? (
    <p role="alert" className="notice error">
      {error}{' '}
      <button type="button" onClick={retry}>
        Retry
      </button>
    </p>
  ) : (
    <p role="status">Loading…</p>
  );
}
function NeedsRestart({ what, onSection }: { what: string; onSection: (section: string) => void }) {
  return (
    <p className="muted">
      {what} come from the server file and need a restart to change.{' '}
      <button type="button" className="link-button" onClick={() => onSection(fileSection)}>
        Server file settings
      </button>
    </p>
  );
}
const appliesNow = (
  <p className="muted">
    Saving applies at once. No restart is needed, and the setting survives restarts.
  </p>
);

export function Network({ onSessionExpired, onSection }: ServerSectionProps) {
  const { settings, error, retry } = useServerSettings(onSessionExpired);
  return (
    <div className="server-settings">
      <section aria-label="Addresses">
        <h3>Addresses</h3>
        {settings ? (
          <>
            <p>
              You are using a{' '}
              <strong>{settings.ingress === 'Private' ? 'private' : 'public'}</strong> address of
              this server.
            </p>
            <ul className="server-facts">
              {settings.file.listeners.map((listener) => (
                <li key={listener.option}>
                  <code>{listener.address}</code>
                  <span>
                    {listener.access === 'private'
                      ? 'Private: every page, including management'
                      : listener.access === 'playback'
                        ? 'Local playback for apps'
                        : 'Public: browsing and playback' +
                          (settings.exposure.public_administration
                            ? ', editing and administration'
                            : settings.exposure.public_curation
                              ? ' and editing'
                              : '')}
                  </span>
                </li>
              ))}
            </ul>
            <h4>What public addresses allow</h4>
            <dl className="settings-facts">
              <dt>Browsing and playback</dt>
              <dd>Yes</dd>
              <dt>Editing collections</dt>
              <dd>
                {settings.exposure.public_curation || settings.exposure.public_administration
                  ? 'Yes'
                  : 'No, private addresses only'}
              </dd>
              <dt>Administration</dt>
              <dd>
                {settings.exposure.public_administration ? 'Yes' : 'No, private addresses only'}
              </dd>
            </dl>
            <p className="muted">
              Whether an address is private or public is decided by the address itself, never by
              where a request comes from or by proxy headers.
            </p>
            <NeedsRestart what="Addresses and public access" onSection={onSection} />
          </>
        ) : (
          <Loading error={error} retry={retry} />
        )}
      </section>
      <section aria-label="Certificate">
        <h3>Certificate</h3>
        <p>
          To download the server’s certificate and trust it on a device, go to{' '}
          <button type="button" className="link-button" onClick={() => onSection('devices')}>
            You → Devices and apps
          </button>
          .
        </p>
      </section>
      <AudioConnectionSettings onSessionExpired={onSessionExpired} />
    </div>
  );
}

export function Performance({ onSessionExpired, onSection }: ServerSectionProps) {
  const { settings, error, retry } = useServerSettings(onSessionExpired);
  return (
    <div className="server-settings">
      <AudioCacheSettings onSessionExpired={onSessionExpired} onSection={onSection} />
      <WorkerSettings onSessionExpired={onSessionExpired} file={settings?.file.jobs} />
      <section aria-label="Audio encoder">
        <h3>Audio encoder</h3>
        <p>FFmpeg converts audio for playback and downloads.</p>
        {settings ? (
          <>
            <ul className="server-facts">
              {settings.file.encoders.map((encoder) => (
                <li key={encoder.tool}>
                  <strong>{toolName(encoder.tool)}</strong>
                  <span>{encoderState(encoder)}</span>
                </li>
              ))}
            </ul>
            <NeedsRestart what="Encoders" onSection={onSection} />
          </>
        ) : (
          <Loading error={error} retry={retry} />
        )}
      </section>
    </div>
  );
}
function toolName(tool: string) {
  return ({ flac: 'FLAC', opus: 'Opus', ffmpeg: 'FFmpeg' } as Record<string, string>)[tool] ?? tool;
}
function encoderState(encoder: S['EncoderSetting']) {
  switch (encoder.state) {
    case 'found':
      return `Working${encoder.version ? `: ${encoder.version}` : ''}`;
    case 'unavailable':
      return `Set to ${encoder.path}, but it did not run when the server started`;
    case 'not_checked':
      return `Uses ${encoder.path}; checked when audio first plays`;
    default:
      return 'Not set up';
  }
}

export function Backups({ onSessionExpired, onSection }: ServerSectionProps) {
  const { settings, error, retry } = useServerSettings(onSessionExpired);
  if (!settings) return <Loading error={error} retry={retry} />;
  return (
    <div className="server-settings">
      <BackupReminder value={settings.backup_reminder} />
      <NeedsRestart what="The reminder and how often it asks" onSection={onSection} />
      <section aria-label="Make a backup">
        <h3>Make a backup</h3>
        <p>
          Backups run from the command line on the server computer, with the server stopped. A
          backup holds the archive, the state folder and the server file. It does not hold the
          conversion cache, server folders, game catalog files or encoders.
        </p>
        <pre className="server-command">{`collector-server --config "${settings.file.path || '/path/to/collector.toml'}" backup --destination /path/to/new-backup\ncollector-server validate-backup --backup /path/to/new-backup`}</pre>
        <p className="muted">
          In the container setup, run the <code>cli</code> service's backup command instead (see the
          container guide). The destination must be a new folder outside the archive and state
          folders. Keep backups private: they contain password hashes and the certificate’s private
          key.
        </p>
      </section>
    </div>
  );
}

function BackupReminder({ value }: { value: Settings['backup_reminder'] }) {
  const messages: Record<S['BackupReminderStatus'], string> = {
    unknown: 'No completed backup recorded.',
    recent: 'Backup is up to date.',
    due: 'Backup is overdue.',
    failed: 'The last backup failed.',
    unconfirmed: 'The last backup result is unknown.',
  };
  return (
    <section aria-label="Backup reminder">
      <h3>Backup reminder</h3>
      {value ? (
        <>
          <p role="status" className={value.status === 'recent' ? 'muted' : 'notice'}>
            {messages[value.status]}
          </p>
          {value.externally_managed ? (
            <p>Dates entered in the server file. Junk Collector does not check this backup.</p>
          ) : (
            value.status !== 'unknown' && <p>From the last Junk Collector backup.</p>
          )}
          {value.last_completed_at && (
            <p>
              Last backup:{' '}
              <time dateTime={value.last_completed_at}>
                {new Date(value.last_completed_at).toLocaleString()}
              </time>
            </p>
          )}
          <p className="muted">
            Reminds after {value.after_days} days. The reminder does not run backups.
          </p>
        </>
      ) : (
        <p className="muted">Backup reminders are off.</p>
      )}
    </section>
  );
}

// Everything the server file sets, read-only, in one place.
export function ServerFile({ onSessionExpired }: ServerSectionProps) {
  const { settings, error, retry } = useServerSettings(onSessionExpired);
  if (!settings) return <Loading error={error} retry={retry} />;
  const file: FileSettings = settings.file;
  const yes = (value: boolean) => (value ? 'Yes' : 'No');
  const set = (value: boolean) => (value ? 'Set (not shown)' : 'Not set');
  return (
    <div className="server-settings server-file">
      <p>
        These come from the server file
        {file.path ? (
          <>
            {' '}
            <code>{file.path}</code>
          </>
        ) : (
          ''
        )}
        . They can’t be changed here: edit the file on the server computer and restart the server.
        Values shown are the ones the server started with.
      </p>
      <FileGroup
        title="Storage"
        rows={[
          ['Archive folder', <code>{file.archive}</code>],
          ['State folder', <code>{file.state}</code>],
        ]}
      />
      <FileGroup
        title="Accounts"
        rows={[
          [
            'Several accounts (multi_user)',
            file.multi_user ? 'Yes: people type a username' : 'No: signs in as the default account',
          ],
        ]}
      />
      <FileGroup
        title="Addresses"
        rows={[
          ...file.listeners.map(
            (listener) =>
              [
                listener.option,
                <>
                  <code>{listener.address}</code> (
                  {
                    { private: 'private', public: 'public', playback: 'local playback' }[
                      listener.access
                    ]
                  }
                  )
                </>,
              ] as [string, React.ReactNode],
          ),
          ['Allowed browser addresses', list(file.allowed_origins)],
          ['Addresses given to apps', list(file.endpoints)],
          ['Names in the certificate', list(file.tls_names)],
          [
            'Passkey address',
            file.authentication_origin ? <code>{file.authentication_origin}</code> : 'Not set',
          ],
        ]}
      />
      <FileGroup
        title="Public access"
        rows={[
          [
            'Editing on public addresses',
            yes(!!(file.exposure.public_curation || file.exposure.public_administration)),
          ],
          ['Administration on public addresses', yes(!!file.exposure.public_administration)],
        ]}
      />
      <FileGroup
        title="Audio"
        rows={[
          ['Audio over the normal connection at start', yes(file.remote_media_allowed)],
          [
            'Separate audio address',
            file.remote_media_address ? <code>{file.remote_media_address}</code> : 'Not set',
          ],
          [
            'Conversion cache folder',
            file.audio_cache.path ? <code>{file.audio_cache.path}</code> : 'Default (in state)',
          ],
          [
            'Conversion cache limit at start',
            file.audio_cache.max_bytes === 0 ? 'Off (0)' : formatBytes(file.audio_cache.max_bytes),
          ],
          ['Tracks ahead at start', String(file.audio_cache.tracks_ahead)],
          ...file.encoders.map(
            (encoder) =>
              [`${toolName(encoder.tool)} encoder`, encoderState(encoder)] as [
                string,
                React.ReactNode,
              ],
          ),
        ]}
      />
      <p className="muted">
        Network and certificate → Audio connection can change the first audio setting without a
        restart; Performance can change the conversion cache limit and tracks ahead.
      </p>
      <FileGroup
        title="Background workers"
        rows={[
          ['Processing workers at start', String(file.jobs.processing_workers)],
          ['Simultaneous copies at start', String(file.jobs.copy_workers)],
        ]}
      />
      <p className="muted">Performance can change these without a restart.</p>
      <FileGroup
        title="Backup reminder"
        rows={[
          [
            'Reminder',
            file.backup_reminder
              ? `After ${file.backup_reminder.after_days} days${file.backup_reminder.externally_managed ? ', for backups made outside Junk Collector' : ''}`
              : 'Off',
          ],
        ]}
      />
      <FileGroup
        title="Server folders"
        rows={
          file.inboxes.length
            ? file.inboxes.map(
                (inbox) => [inbox.name, <code>{inbox.path}</code>] as [string, React.ReactNode],
              )
            : [['Server folders', 'None']]
        }
      />
      <FileGroup
        title="Online lookups and catalogs"
        rows={[
          ['MusicBrainz contact', set(file.musicbrainz_contact_set)],
          ['AcoustID key', set(file.acoustid_key_set)],
          ['Discogs token', set(file.discogs_token_set)],
          ['Game catalog files', String(file.catalog_files)],
        ]}
      />
    </div>
  );
}
function list(values: string[]) {
  return values.length ? (
    <>
      {values.map((value, index) => (
        <React.Fragment key={value}>
          {index ? ', ' : ''}
          <code>{value}</code>
        </React.Fragment>
      ))}
    </>
  ) : (
    'None'
  );
}
function FileGroup({ title, rows }: { title: string; rows: [string, React.ReactNode][] }) {
  return (
    <section aria-label={title}>
      <h3>{title}</h3>
      <dl className="server-file-facts">
        {rows.map(([label, value]) => (
          <React.Fragment key={label}>
            <dt>{label}</dt>
            <dd>{value}</dd>
          </React.Fragment>
        ))}
      </dl>
    </section>
  );
}

const MiB = 1024 * 1024;
const GiB = 1024 * 1024 * 1024;
type CacheUnit = 'MiB' | 'GiB';

function formatBytes(value: number) {
  return value < 1024
    ? `${value} B`
    : value < MiB
      ? `${(value / 1024).toLocaleString(undefined, { maximumFractionDigits: 1 })} KiB`
      : value < GiB
        ? `${(value / MiB).toLocaleString(undefined, { maximumFractionDigits: 1 })} MiB`
        : `${(value / GiB).toLocaleString(undefined, { maximumFractionDigits: 2 })} GiB`;
}

function splitCacheLimit(maxBytes: number): { amount: string; unit: CacheUnit } {
  if (maxBytes === 0) return { amount: '0', unit: 'GiB' };
  if (maxBytes >= GiB && maxBytes % GiB === 0)
    return { amount: String(maxBytes / GiB), unit: 'GiB' };
  if (maxBytes >= MiB && maxBytes % MiB === 0)
    return { amount: String(maxBytes / MiB), unit: 'MiB' };
  if (maxBytes >= GiB) return { amount: String(Number((maxBytes / GiB).toFixed(2))), unit: 'GiB' };
  return { amount: String(Math.max(1, Math.round(maxBytes / MiB))), unit: 'MiB' };
}

function parseCacheLimitBytes(amount: string, unit: CacheUnit): number | null {
  const trimmed = amount.trim();
  if (!trimmed) return null;
  const parsed = Number(trimmed);
  if (!Number.isFinite(parsed) || parsed < 0) return null;
  const computed = Math.round(parsed * (unit === 'GiB' ? GiB : MiB));
  if (!Number.isSafeInteger(computed) || computed < 0) return null;
  return computed;
}

function AudioCacheSettings({
  onSessionExpired,
  onSection,
}: {
  onSessionExpired: () => void;
  onSection: (section: string) => void;
}) {
  const [value, setValue] = useState<S['AudioCacheAdminView']>(),
    [limitAmount, setLimitAmount] = useState('5'),
    [limitUnit, setLimitUnit] = useState<CacheUnit>('GiB'),
    [limitEdited, setLimitEdited] = useState(false),
    [tracksAhead, setTracksAhead] = useState(2),
    [busy, setBusy] = useState(false),
    [confirmClear, setConfirmClear] = useState(false),
    [notice, setNotice] = useState(''),
    [error, setError] = useState(''),
    [tick, setTick] = useState(0);
  const lifecycle = useRef(new AbortController()),
    saveReceipt = useRef<{ body: string; key: string } | undefined>(undefined),
    clearReceipt = useRef<string | undefined>(undefined);

  function applyView(v: S['AudioCacheAdminView']) {
    setValue(v);
    const split = splitCacheLimit(v.max_bytes);
    setLimitAmount(split.amount);
    setLimitUnit(split.unit);
    setLimitEdited(false);
    setTracksAhead(v.tracks_ahead);
  }

  function fail(e: unknown) {
    setError(requestErrorMessage(e));
    if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
  }

  useEffect(() => {
    const controller = new AbortController();
    lifecycle.current = controller;
    setValue(undefined);
    setError('');
    setConfirmClear(false);
    clearReceipt.current = undefined;
    void api<S['AudioCacheAdminView']>('/admin/audio-cache', { signal: controller.signal })
      .then((v) => {
        if (!controller.signal.aborted) applyView(v);
      })
      .catch((e) => {
        if (!controller.signal.aborted) fail(e);
      });
    return () => controller.abort();
  }, [tick]);

  const plannedMaxBytes = !value
    ? null
    : limitEdited
      ? parseCacheLimitBytes(limitAmount, limitUnit)
      : value.max_bytes;
  const unsaved =
    !!value && (plannedMaxBytes !== value.max_bytes || tracksAhead !== value.tracks_ahead);

  async function save() {
    if (!value) return;
    if (plannedMaxBytes === null) {
      setError('Enter a valid non-negative cache size limit.');
      return;
    }
    const signal = lifecycle.current.signal;
    setBusy(true);
    setError('');
    setNotice('');
    setConfirmClear(false);
    const body = JSON.stringify({
      expected_revision: value.revision,
      max_bytes: plannedMaxBytes,
      tracks_ahead: tracksAhead,
    });
    if (saveReceipt.current?.body !== body)
      saveReceipt.current = { body, key: crypto.randomUUID() };
    try {
      const updated = await api<S['AudioCacheAdminView']>('/admin/audio-cache', {
        signal,
        method: 'PUT',
        headers: { 'Idempotency-Key': saveReceipt.current.key },
        body,
      });
      if (!signal.aborted) {
        applyView(updated);
        saveReceipt.current = undefined;
        setNotice(
          updated.max_bytes === 0
            ? 'Conversion cache turned off and cleared.'
            : 'Conversion cache settings saved.',
        );
      }
    } catch (e) {
      if (!signal.aborted) fail(e);
    } finally {
      if (!signal.aborted) setBusy(false);
    }
  }

  async function clearCache() {
    if (!value) return;
    const signal = lifecycle.current.signal;
    setBusy(true);
    setError('');
    setNotice('');
    clearReceipt.current ??= crypto.randomUUID();
    try {
      const updated = await api<S['AudioCacheAdminView']>('/admin/audio-cache/clear', {
        signal,
        method: 'POST',
        headers: { 'Idempotency-Key': clearReceipt.current },
      });
      if (!signal.aborted) {
        // Keep form inputs and the loaded settings revision intact so clearing
        // never discards unsaved edits or masks a concurrent settings update.
        setValue((prev) =>
          prev
            ? {
                ...prev,
                used_bytes: updated.used_bytes,
                file_count: updated.file_count,
                active_conversions: updated.active_conversions,
              }
            : updated,
        );
        clearReceipt.current = undefined;
        setConfirmClear(false);
        setNotice('Conversion cache emptied.');
      }
    } catch (e) {
      if (!signal.aborted) fail(e);
    } finally {
      if (!signal.aborted) setBusy(false);
    }
  }

  return (
    <section aria-label="Conversion cache">
      <h3>Conversion cache</h3>
      <p>
        Tracks converted for playback or downloads are kept in a size-limited cache so repeat plays
        and downloads start right away. The oldest unused tracks are removed automatically when the
        cache fills up. Backups skip this folder.
      </p>
      {appliesNow}
      {value && (
        <dl className="settings-facts">
          <dt>Status</dt>
          <dd>{value.max_bytes === 0 ? 'Off' : 'On'}</dd>
          <dt>Space used</dt>
          <dd>
            {value.max_bytes > 0
              ? `${formatBytes(value.used_bytes)} of ${formatBytes(value.max_bytes)}`
              : formatBytes(value.used_bytes)}
          </dd>
          <dt>Cached tracks</dt>
          <dd>
            {value.file_count}
            {value.active_conversions > 0 ? ` (${value.active_conversions} converting now)` : ''}
          </dd>
          <dt>Cache folder</dt>
          <dd>
            <code>{value.path}</code>
          </dd>
        </dl>
      )}
      <form
        data-unsaved={unsaved}
        onSubmit={(e) => {
          e.preventDefault();
          void save();
        }}
      >
        <fieldset disabled={!value || busy}>
          <div className="form-grid">
            <label>
              Cache size limit
              <input
                type="number"
                required
                min="0"
                step="any"
                value={limitAmount}
                onChange={(e) => {
                  setLimitAmount(e.target.value);
                  setLimitEdited(true);
                }}
              />
            </label>
            <label>
              Size unit
              <select
                value={limitUnit}
                onChange={(e) => {
                  setLimitUnit(e.target.value as CacheUnit);
                  setLimitEdited(true);
                }}
              >
                <option value="MiB">MiB</option>
                <option value="GiB">GiB</option>
              </select>
            </label>
            <label>
              Tracks ahead
              <input
                type="number"
                required
                min="0"
                max="20"
                step="1"
                value={tracksAhead}
                onChange={(e) => setTracksAhead(Number(e.target.value))}
              />
            </label>
          </div>
          <p className="muted">
            Set the size limit to 0 to turn caching off (tracks still play and download using
            temporary files deleted right away). Tracks ahead prepares upcoming queue tracks in the
            background while listening (0 turns pre-conversion off).
            {value &&
              ` Server file defaults: ${value.defaults.max_bytes === 0 ? 'Off (0)' : formatBytes(value.defaults.max_bytes)}, ${value.defaults.tracks_ahead} ahead.`}
          </p>
          <div className="row-actions">
            <button>Save cache settings</button>
            {!confirmClear && (
              <button
                type="button"
                onClick={() => {
                  clearReceipt.current = undefined;
                  setNotice('');
                  setError('');
                  setConfirmClear(true);
                }}
              >
                Empty cache
              </button>
            )}
          </div>
        </fieldset>
      </form>
      {confirmClear && (
        <div
          role="region"
          aria-label="Confirm empty conversion cache"
          className="account-confirm account-confirm-danger"
        >
          <p>
            Empty the conversion cache? Cached tracks will be converted again next time they are
            played or downloaded.
          </p>
          <div className="row-actions">
            <button type="button" disabled={busy} onClick={() => void clearCache()}>
              Confirm empty cache
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => {
                clearReceipt.current = undefined;
                setConfirmClear(false);
              }}
            >
              Cancel
            </button>
          </div>
        </div>
      )}
      <NeedsRestart what="The cache folder and its defaults" onSection={onSection} />
      {notice && <p role="status">{notice}</p>}
      {error && (
        <p className="notice error" role="alert">
          {error} <button onClick={() => setTick((v) => v + 1)}>Reload cache settings</button>
        </p>
      )}
    </section>
  );
}

function WorkerSettings({
  onSessionExpired,
  file,
}: {
  onSessionExpired: () => void;
  file?: S['JobSettings'];
}) {
  const [value, setValue] = useState<S['WorkerSettings']>(),
    [workers, setWorkers] = useState(4),
    [copies, setCopies] = useState(1),
    [busy, setBusy] = useState(false),
    [notice, setNotice] = useState(''),
    [error, setError] = useState(''),
    [tick, setTick] = useState(0);
  const lifecycle = useRef(new AbortController()),
    receipt = useRef<{ body: string; key: string } | undefined>(undefined);
  function fail(e: unknown) {
    setError(requestErrorMessage(e));
    if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
  }
  useEffect(() => {
    const controller = new AbortController();
    lifecycle.current = controller;
    setValue(undefined);
    void api<S['WorkerSettings']>('/admin/workers', { signal: controller.signal })
      .then((v) => {
        if (!controller.signal.aborted) {
          setValue(v);
          setWorkers(v.jobs.processing_workers);
          setCopies(v.jobs.copy_workers);
        }
      })
      .catch((e) => {
        if (!controller.signal.aborted) fail(e);
      });
    return () => controller.abort();
  }, [tick]);
  async function save() {
    if (!value) return;
    const signal = lifecycle.current.signal;
    setBusy(true);
    setError('');
    setNotice('');
    const body = JSON.stringify({
      expected_revision: value.revision,
      jobs: { processing_workers: workers, copy_workers: copies },
    });
    if (receipt.current?.body !== body) receipt.current = { body, key: crypto.randomUUID() };
    try {
      const v = await api<S['WorkerSettings']>('/admin/workers', {
        signal,
        method: 'PUT',
        headers: { 'Idempotency-Key': receipt.current.key },
        body,
      });
      if (!signal.aborted) {
        setValue(v);
        receipt.current = undefined;
        setNotice('Worker limits saved. Running work finishes before a lower limit takes effect.');
      }
    } catch (e) {
      if (!signal.aborted) fail(e);
    } finally {
      if (!signal.aborted) setBusy(false);
    }
  }
  return (
    <section aria-label="Background workers">
      <h3>Background workers</h3>
      <p>
        How many imports, checks and conversions run at once. More workers finish sooner but use
        more processor, memory and disk.
      </p>
      {appliesNow}
      <form
        data-unsaved={
          !!value &&
          (workers !== value.jobs.processing_workers || copies !== value.jobs.copy_workers)
        }
        onSubmit={(e) => {
          e.preventDefault();
          void save();
        }}
      >
        <fieldset disabled={!value || busy}>
          <div className="form-grid">
            <label>
              Processing workers
              <input
                type="number"
                required
                min="1"
                max="255"
                value={workers}
                onChange={(e) => setWorkers(Number(e.target.value))}
              />
            </label>
            <label>
              Simultaneous server folder copies
              <input
                type="number"
                required
                min="1"
                max={workers}
                value={copies}
                onChange={(e) => setCopies(Number(e.target.value))}
              />
            </label>
          </div>
          <p className="muted">
            Copies count toward the processing limit.
            {file &&
              ` The server file starts with ${file.processing_workers} and ${file.copy_workers}.`}
          </p>
          <button>Save worker limits</button>
        </fieldset>
      </form>
      {notice && <p role="status">{notice}</p>}
      {error && (
        <p className="notice error" role="alert">
          {error} <button onClick={() => setTick((v) => v + 1)}>Reload worker settings</button>
        </p>
      )}
    </section>
  );
}
function AudioConnectionSettings({ onSessionExpired }: { onSessionExpired: () => void }) {
  const [value, setValue] = useState<S['AudioConnectionSettings']>(),
    [separate, setSeparate] = useState(false),
    [busy, setBusy] = useState(false),
    [notice, setNotice] = useState(''),
    [error, setError] = useState(''),
    [tick, setTick] = useState(0);
  const lifecycle = useRef(new AbortController()),
    receipt = useRef<{ body: string; key: string } | undefined>(undefined);
  function fail(e: unknown) {
    setError(requestErrorMessage(e));
    if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
  }
  useEffect(() => {
    const controller = new AbortController();
    lifecycle.current = controller;
    setBusy(false);
    setValue(undefined);
    setError('');
    void api<S['AudioConnectionSettings']>('/admin/audio-connection', { signal: controller.signal })
      .then((v) => {
        if (!controller.signal.aborted) {
          setValue(v);
          setSeparate(!v.remote_media_allowed);
        }
      })
      .catch((e) => {
        if (!controller.signal.aborted) fail(e);
      });
    return () => controller.abort();
  }, [tick]);
  async function save() {
    if (!value) return;
    const signal = lifecycle.current.signal;
    setBusy(true);
    setError('');
    setNotice('');
    const body = JSON.stringify({
      expected_revision: value.revision,
      remote_media_allowed: !separate,
    });
    if (receipt.current?.body !== body) receipt.current = { body, key: crypto.randomUUID() };
    try {
      const v = await api<S['AudioConnectionSettings']>('/admin/audio-connection', {
        signal,
        method: 'PUT',
        headers: { 'Idempotency-Key': receipt.current.key },
        body,
      });
      if (!signal.aborted) {
        setValue(v);
        receipt.current = undefined;
        window.dispatchEvent(new Event('collector-audio-connection-changed'));
        setNotice('Audio connection saved. Other apps may need to reconnect.');
      }
    } catch (e) {
      if (!signal.aborted) fail(e);
    } finally {
      if (!signal.aborted) setBusy(false);
    }
  }
  return (
    <section aria-label="Audio connection">
      <h3>Audio connection</h3>
      <p>
        Audio normally uses the same connection as the website, including through a proxy or tunnel.
      </p>
      {appliesNow}
      <form
        data-unsaved={!!value && separate !== !value.remote_media_allowed}
        onSubmit={(e) => {
          e.preventDefault();
          void save();
        }}
      >
        <fieldset disabled={!value || busy}>
          <label className="inline-check">
            <input
              type="checkbox"
              checked={separate}
              onChange={(e) => setSeparate(e.target.checked)}
            />{' '}
            Require a separate audio connection
          </label>
          <p className="muted">
            Turn this on if your proxy or tunnel provider blocks audio. Playback then needs a
            private route or a separate HTTPS media address.
          </p>
          <button>Save audio connection</button>
        </fieldset>
      </form>
      {notice && <p role="status">{notice}</p>}
      {error && (
        <p className="notice error" role="alert">
          {error} <button onClick={() => setTick((v) => v + 1)}>Reload audio connection</button>
        </p>
      )}
    </section>
  );
}
