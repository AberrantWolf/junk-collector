import React, {
  api,
  isApiRequestError,
  requestErrorMessage,
  useEffect,
  useRef,
  useState,
  type CollectionSettingsProps,
} from '../shared/runtime';
import type { components } from '../generated/api';

type Catalog = components['schemas']['MusicCollectionExportCatalog'];
type Album = components['schemas']['MusicCollectionExportAlbum'];

type DirectoryHandle = {
  getFileHandle(
    name: string,
    options?: { create?: boolean },
  ): Promise<{
    createWritable(): Promise<WritableStream<Uint8Array>>;
  }>;
};

type WindowWithDirectoryPicker = Window & {
  showDirectoryPicker?: (options?: { mode?: 'read' | 'readwrite' }) => Promise<DirectoryHandle>;
};

function filenameFromResponse(response: Response, fallbackTitle: string): string {
  const header = response.headers.get('content-disposition') || '';
  const utf8Match = /filename\*=UTF-8''([^;\s]+)/i.exec(header);
  if (utf8Match?.[1]) {
    try {
      return decodeURIComponent(utf8Match[1]);
    } catch {
      // fall through
    }
  }
  const plain = fallbackTitle.replace(/[\\/:*?"<>|]/g, '_').trim() || 'Album';
  return `${plain}.zip`;
}

function albumDownloadUrl(album: Album, format: string): string {
  if (format.startsWith('opus:')) {
    const bitrate = Number(format.slice(5));
    if (bitrate > 0 && album.opus_bitrates?.includes(bitrate)) {
      return `/api/v1/items/${album.item_id}/music-exports/album.zip?opus_bitrate_kbps=${bitrate}`;
    }
  }
  return `/api/v1/items/${album.item_id}/music-exports/album.zip`;
}

export default function DownloadAlbums({ collection, onSessionExpired }: CollectionSettingsProps) {
  const [catalog, setCatalog] = useState<Catalog | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const [search, setSearch] = useState('');
  const [selected, setSelected] = useState<Set<string>>(() => new Set());
  const [format, setFormat] = useState('default');
  const [running, setRunning] = useState(false);
  const [progress, setProgress] = useState('');
  const [completed, setCompleted] = useState(0);
  const [failed, setFailed] = useState<{ item_id: string; title: string; error: string }[]>([]);
  const abortRef = useRef<AbortController | null>(null);

  useEffect(() => {
    const controller = new AbortController();
    setLoading(true);
    setError('');
    api<Catalog>(`/collections/${collection.id}/music-exports`, {
      signal: controller.signal,
      operation: 'Load downloadable albums',
    })
      .then((data) => {
        if (controller.signal.aborted) return;
        setCatalog(data);
        setSelected(new Set(data.albums.map((a) => a.item_id)));
      })
      .catch((value) => {
        if (controller.signal.aborted) return;
        if (isApiRequestError(value) && value.status === 401) {
          onSessionExpired();
          return;
        }
        setError(requestErrorMessage(value));
      })
      .finally(() => {
        if (!controller.signal.aborted) setLoading(false);
      });
    return () => controller.abort();
  }, [collection.id, onSessionExpired]);

  useEffect(() => () => abortRef.current?.abort(), []);

  const term = search.trim().toLowerCase();
  const visibleAlbums: Album[] = !catalog
    ? []
    : !term
      ? catalog.albums
      : catalog.albums.filter(
          (a) => a.title.toLowerCase().includes(term) || a.subtitle.toLowerCase().includes(term),
        );

  const opusBitrateSet = new Set<number>();
  for (const album of catalog?.albums ?? []) {
    for (const rate of album.opus_bitrates ?? []) opusBitrateSet.add(rate);
  }
  const opusBitrates = [...opusBitrateSet].sort((a, b) => a - b);

  const selectedAlbums: Album[] = (catalog?.albums ?? []).filter((a) => selected.has(a.item_id));

  const canPickDirectory =
    typeof window !== 'undefined' &&
    typeof (window as WindowWithDirectoryPicker).showDirectoryPicker === 'function';

  async function runDownload(albumsToDownload: Album[], toDirectory: boolean) {
    if (!albumsToDownload.length || running) return;
    let dirHandle: DirectoryHandle | null = null;
    if (toDirectory) {
      const picker = (window as WindowWithDirectoryPicker).showDirectoryPicker;
      if (!picker) return;
      try {
        dirHandle = await picker({ mode: 'readwrite' });
      } catch (err) {
        if (err instanceof DOMException && err.name === 'AbortError') return;
        setError(requestErrorMessage(err));
        return;
      }
    }

    const controller = new AbortController();
    abortRef.current = controller;
    setRunning(true);
    setError('');
    setCompleted(0);
    setFailed([]);

    let done = 0;
    const failures: { item_id: string; title: string; error: string }[] = [];
    const usedNames = new Set<string>();

    for (let i = 0; i < albumsToDownload.length; i++) {
      if (controller.signal.aborted) break;
      const album = albumsToDownload[i];
      setProgress(`Downloading ${i + 1} of ${albumsToDownload.length}: ${album.title}…`);
      try {
        const response = await fetch(albumDownloadUrl(album, format), {
          credentials: 'same-origin',
          signal: controller.signal,
        });
        if (response.status === 401) {
          onSessionExpired();
          break;
        }
        if (!response.ok) {
          let message = `HTTP ${response.status}`;
          try {
            const body = (await response.json()) as { error?: { message?: string } };
            if (body?.error?.message) message = body.error.message;
          } catch {
            // ignore non-JSON error body
          }
          throw new Error(message);
        }

        let filename = filenameFromResponse(response, album.title);
        if (usedNames.has(filename.toLowerCase())) {
          const stem = filename.replace(/\.zip$/i, '');
          let n = 2;
          while (usedNames.has(`${stem} (${n}).zip`.toLowerCase())) n++;
          filename = `${stem} (${n}).zip`;
        }
        usedNames.add(filename.toLowerCase());

        if (dirHandle && response.body) {
          const fileHandle = await dirHandle.getFileHandle(filename, { create: true });
          const writable = await fileHandle.createWritable();
          await response.body.pipeTo(writable, { signal: controller.signal });
        } else {
          const blob = await response.blob();
          const url = URL.createObjectURL(blob);
          const link = document.createElement('a');
          link.href = url;
          link.download = filename;
          document.body.appendChild(link);
          link.click();
          link.remove();
          setTimeout(() => URL.revokeObjectURL(url), 10_000);
        }
        done++;
        setCompleted(done);
      } catch (err) {
        if (controller.signal.aborted) break;
        failures.push({
          item_id: album.item_id,
          title: album.title,
          error: requestErrorMessage(err),
        });
        setFailed([...failures]);
      }
    }

    abortRef.current = null;
    setRunning(false);
    if (controller.signal.aborted) {
      setProgress(`Stopped after ${done} of ${albumsToDownload.length} albums.`);
    } else if (failures.length) {
      setProgress(
        `Downloaded ${done} of ${albumsToDownload.length} albums (${failures.length} failed).`,
      );
    } else {
      setProgress(`Downloaded all ${done} ${done === 1 ? 'album' : 'albums'}.`);
    }
  }

  return (
    <section className="embedded-panel download-albums" data-unsaved={running ? 'true' : undefined}>
      <p className="muted">
        Download albums as ZIP archives one at a time, without caching ZIPs on the server. Raw CD
        rips and WAVs encode to tagged FLAC on the fly; lossy originals download as tagged copies.
      </p>
      {loading && <p role="status">Checking collection…</p>}
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      {catalog && !catalog.downloads_allowed && (
        <p className="notice">
          Album downloads require a local connection on this server. Open Junk Collector on the
          local network or enable remote audio in Server settings.
        </p>
      )}
      {catalog && (
        <>
          <p>
            <strong>
              {catalog.albums.length} {catalog.albums.length === 1 ? 'album' : 'albums'}
            </strong>{' '}
            ready to download
            {catalog.skipped_count > 0 && (
              <span className="muted">
                {' '}
                · {catalog.skipped_count} skipped (incomplete, needs review, or failed check)
              </span>
            )}
          </p>
          {catalog.albums.length > 0 && (
            <>
              <div className="download-albums-controls">
                <label>
                  Format
                  <select
                    value={format}
                    disabled={running || !catalog.downloads_allowed}
                    onChange={(e) => setFormat(e.target.value)}
                  >
                    <option value="default">Best available (FLAC / tagged originals)</option>
                    {opusBitrates.map((rate) => (
                      <option key={rate} value={`opus:${rate}`}>
                        Opus {rate}k (falls back to default if not prepared)
                      </option>
                    ))}
                  </select>
                </label>
                <label>
                  Filter
                  <input
                    type="search"
                    value={search}
                    disabled={running}
                    placeholder="Filter albums…"
                    onChange={(e) => setSearch(e.target.value)}
                  />
                </label>
              </div>
              <div className="download-albums-actions">
                <button
                  type="button"
                  className="primary"
                  disabled={running || !catalog.downloads_allowed || selectedAlbums.length === 0}
                  onClick={() => void runDownload(selectedAlbums, false)}
                >
                  Download {selectedAlbums.length}{' '}
                  {selectedAlbums.length === 1 ? 'album' : 'albums'} in sequence
                </button>
                {canPickDirectory && (
                  <button
                    type="button"
                    disabled={running || !catalog.downloads_allowed || selectedAlbums.length === 0}
                    onClick={() => void runDownload(selectedAlbums, true)}
                  >
                    Save to folder…
                  </button>
                )}
                {running && (
                  <button type="button" onClick={() => abortRef.current?.abort()}>
                    Stop
                  </button>
                )}
                {!running && failed.length > 0 && (
                  <button
                    type="button"
                    onClick={() => {
                      const failedIds = new Set(failed.map((f) => f.item_id));
                      void runDownload(
                        catalog.albums.filter((a) => failedIds.has(a.item_id)),
                        false,
                      );
                    }}
                  >
                    Retry {failed.length} failed
                  </button>
                )}
              </div>
              {progress && (
                <p role="status" className="download-albums-status">
                  {progress}
                  {running && completed > 0 ? ` (${completed} done)` : ''}
                </p>
              )}
              {failed.length > 0 && (
                <ul className="download-albums-failures">
                  {failed.map((f) => (
                    <li key={f.item_id} className="error">
                      {f.title}: {f.error}
                    </li>
                  ))}
                </ul>
              )}
              <div className="download-albums-select-bar">
                <button
                  type="button"
                  disabled={running}
                  onClick={() =>
                    setSelected((prev) => {
                      const next = new Set(prev);
                      for (const a of visibleAlbums) next.add(a.item_id);
                      return next;
                    })
                  }
                >
                  Select all{search.trim() ? ' shown' : ''}
                </button>
                <button
                  type="button"
                  disabled={running}
                  onClick={() =>
                    setSelected((prev) => {
                      const next = new Set(prev);
                      for (const a of visibleAlbums) next.delete(a.item_id);
                      return next;
                    })
                  }
                >
                  Select none{search.trim() ? ' shown' : ''}
                </button>
                <span className="muted">
                  {selectedAlbums.length} of {catalog.albums.length} selected
                </span>
              </div>
              <ul className="download-albums-list">
                {visibleAlbums.map((album) => {
                  const checked = selected.has(album.item_id);
                  return (
                    <li key={album.item_id}>
                      <label>
                        <input
                          type="checkbox"
                          checked={checked}
                          disabled={running}
                          onChange={(e) => {
                            const isChecked = e.target.checked;
                            setSelected((prev) => {
                              const next = new Set(prev);
                              if (isChecked) next.add(album.item_id);
                              else next.delete(album.item_id);
                              return next;
                            });
                          }}
                        />
                        <span className="download-album-meta">
                          <strong>{album.title}</strong>
                          {album.subtitle && <span className="muted"> — {album.subtitle}</span>}
                          <small className="muted">
                            {album.track_count} {album.track_count === 1 ? 'track' : 'tracks'} ·{' '}
                            {album.all_lossless ? 'FLAC' : 'Original'}
                            {album.opus_bitrates?.length
                              ? ` · Opus ${album.opus_bitrates.map((r) => `${r}k`).join(', ')}`
                              : ''}
                          </small>
                        </span>
                      </label>
                    </li>
                  );
                })}
              </ul>
            </>
          )}
        </>
      )}
    </section>
  );
}
