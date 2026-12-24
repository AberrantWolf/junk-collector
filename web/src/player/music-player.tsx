import PlaybackFormatControl from './playback-format';
import { getPlaybackPreference, usePlaybackPreference } from './playback-preference';
import {
  prepareRequestSignature,
  requestPrepareTracks,
  selectTracksToPrepare,
} from './prepare-tracks';
import React, {
  useEffect,
  useRef,
  useState,
  api,
  ApiRequestError,
  isApiRequestError,
  requestErrorMessage,
} from '../shared/runtime';
import {
  useMusicQueue,
  selectMusicTrack,
  removeMusicTrack,
  reorderMusicTrack,
  clearMusicQueue,
  musicTrackUrl,
  streamTrackUrl,
  setMusicPlaybackState,
  registerMusicPlaybackController,
  type PlaybackStatus,
  type QueuedTrack,
} from './music-queue';
import {
  prepareLocalPlayback,
  checkPlaybackAccess,
  playbackUrl,
  remotePlaybackActive,
  normalPlaybackAvailable,
} from './local-playback';
import { useMusicMediaSession, clearMusicMediaSession } from './music-media-session';
import {
  registerMediaSurface,
  claimMediaFocus,
  useMediaFocus,
  type MediaSurfaceProps,
} from './media-dock';
const time = (n: number) => `${Math.floor(n / 60)}:${String(Math.floor(n % 60)).padStart(2, '0')}`;

const dockIcons = {
  previous: 'M5 5h2v14H5z M19 5v14L8 12z',
  play: 'M8 5v14l12-7z',
  pause: 'M7 5h4v14H7z M14 5h4v14h-4z',
  next: 'M17 5h2v14h-2z M5 5v14l11-7z',
  queue: 'M3 5h18v2H3z M3 11h14v2H3z M3 17h10v2H3z',
};
function DockIcon({ name }: { name: keyof typeof dockIcons }) {
  return (
    <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
      <path d={dockIcons[name]} />
    </svg>
  );
}

function QueueArtwork({ collectionId, artwork }: { collectionId: string; artwork?: string }) {
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    setFailed(false);
  }, [artwork]);
  if (artwork && !failed) {
    return (
      <img
        className="queue-art"
        loading="lazy"
        src={`/api/v1/collections/${collectionId}/assets/${artwork}/thumbnail`}
        alt=""
        onError={() => setFailed(true)}
      />
    );
  }
  return (
    <span className="queue-art queue-art-empty" aria-hidden="true">
      ♪
    </span>
  );
}

// When a queued track's media is refused, its entry may have been removed.
// A curator who removed it can still read the entry, marked removed, so the
// player says it was removed rather than that access was lost. Undefined
// when the entry is not removed or can't be read (then access really is
// gone, or the file is missing).
// A 404 can mean the album or its file is gone, or that access to its
// collection was taken away (the server answers both alike), so one
// sentence covers them, and 403 too.
const unavailable = 'This album isn’t available any more.';

async function removedMessage(
  track: QueuedTrack,
  status: number,
  signal?: AbortSignal,
): Promise<string | undefined> {
  if (status === 401) return undefined;
  try {
    const item = await api<{ deleted: boolean; title: string }>(
      `/items/${encodeURIComponent(track.itemId)}`,
      { signal },
    );
    if (item.deleted)
      return `“${item.title || track.album}” was removed, so it stopped playing. Restore it to play it again.`;
  } catch {
    /* Unreadable: the media request's own answer stands. */
  }
  return undefined;
}

export default function MusicPlayer({ onSessionExpired }: MediaSurfaceProps) {
  const queue = useMusicQueue();
  const preference = usePlaybackPreference();
  const current = queue.tracks.find((t) => t.id === queue.current);
  const index = queue.tracks.findIndex((t) => t.id === queue.current);
  const [routeLabel, setRouteLabel] = useState('');
  const live = useRef<{ offset: number; duration: number } | undefined>(undefined);
  const liveSeek = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const resume = useRef<number | undefined>(undefined);
  const [expanded, setExpanded] = useState(false);
  const [error, setError] = useState('');
  const [state, setState] = useState('Ready');
  const [position, setPosition] = useState(0);
  const [duration, setDuration] = useState(0);
  const audio = useRef<HTMLAudioElement | null>(null);
  const dock = useRef<HTMLElement>(null);
  const queueButton = useRef<HTMLButtonElement>(null);
  const generation = useRef(0);
  const active = useRef<string | null>(null);
  const loaded = useRef('');
  const request = useRef<AbortController | undefined>(undefined);
  const diagnosis = useRef<AbortController | undefined>(undefined);
  const prepareController = useRef<AbortController | undefined>(undefined);
  const lastPrepareSignature = useRef('');
  const recoveredGrant = useRef(false);
  const streamCheck = useRef<{ track: string; path?: string } | undefined>(undefined);
  const pendingSeek = useRef<{ element: HTMLAudioElement; position: number } | undefined>(
    undefined,
  );
  const expired = useRef(onSessionExpired);
  expired.current = onSessionExpired;
  const bindAudio = React.useCallback((element: HTMLAudioElement | null) => {
    if (audio.current !== element) {
      clearTimeout(liveSeek.current);
      liveSeek.current = undefined;
      live.current = undefined;
      resume.current = undefined;
      streamCheck.current = undefined;
      generation.current++;
      request.current?.abort();
      diagnosis.current?.abort();
      prepareController.current?.abort();
      prepareController.current = undefined;
      lastPrepareSignature.current = '';
      const previous = audio.current;
      if (previous) {
        clearMusicMediaSession();
        previous.pause();
        previous.removeAttribute('src');
        previous.load();
      }
      audio.current = element;
      loaded.current = '';
      active.current = null;
    }
  }, []);
  function release() {
    clearTimeout(liveSeek.current);
    liveSeek.current = undefined;
    live.current = undefined;
    resume.current = undefined;
    streamCheck.current = undefined;
    clearMusicMediaSession();
    pendingSeek.current = undefined;
    generation.current++;
    request.current?.abort();
    diagnosis.current?.abort();
    prepareController.current?.abort();
    prepareController.current = undefined;
    lastPrepareSignature.current = '';
    active.current = null;
    loaded.current = '';
    const element = audio.current;
    if (element) {
      element.pause();
      element.removeAttribute('src');
      element.load();
    }
    setPosition(0);
    setDuration(0);
    setRouteLabel('');
    setState('Ready');
  }
  useEffect(() => {
    if (active.current !== current?.id) {
      release();
      setError('');
    }
  }, [current?.id]);
  // The bar shows only while something is playing or paused in this tab.
  // A saved queue alone shows a small Resume button instead.
  // Show queue keeps the bar open until it is closed, even while nothing plays.
  const [shown, setShown] = useState(false);
  // An error stays on screen even after playback stops, until it is dismissed.
  const visible =
    shown || expanded || !!error || ['Loading', 'Now playing', 'Paused'].includes(state);
  useEffect(() => {
    if (!visible) return;
    const element = dock.current;
    if (!element) return;
    const observer = new ResizeObserver(() =>
      document.documentElement.style.setProperty(
        '--music-dock-height',
        `${element.getBoundingClientRect().height}px`,
      ),
    );
    observer.observe(element);
    document.body.classList.add('has-music-dock');
    return () => {
      observer.disconnect();
      document.body.classList.remove('has-music-dock');
      document.documentElement.style.removeProperty('--music-dock-height');
    };
  }, [visible]);
  // The queue holds immutable files, including retained historical captures.
  async function checkTrack(track: QueuedTrack, signal: AbortSignal, renew = false) {
    await prepareLocalPlayback(signal);
    let source = await playbackUrl(musicTrackUrl(track), signal, renew);
    const head = (url: string) =>
      fetch(url, {
        method: 'HEAD',
        credentials:
          new URL(url, location.href).origin === location.origin ? 'same-origin' : 'omit',
        redirect: 'error',
        signal,
        cache: 'no-store',
      });
    let response = await head(source);
    if (response.status === 401 && source !== musicTrackUrl(track)) {
      source = await playbackUrl(musicTrackUrl(track), signal, true);
      response = await head(source);
    }
    if (!response.ok)
      throw new ApiRequestError(
        response.status,
        `http_${response.status}`,
        'The queued file could not be accessed.',
      );
    return true;
  }
  async function diagnosePlaybackFailure(
    track: QueuedTrack,
    element: HTMLAudioElement,
    token: number,
  ) {
    diagnosis.current?.abort();
    const controller = new AbortController();
    diagnosis.current = controller;
    try {
      const source = await playbackUrl(musicTrackUrl(track), controller.signal);
      const response = await fetch(source, {
        headers: { Range: 'bytes=0-0' },
        credentials:
          new URL(source, location.href).origin === location.origin ? 'same-origin' : 'omit',
        redirect: 'error',
        signal: controller.signal,
        cache: 'no-store',
      });
      if (
        controller.signal.aborted ||
        token !== generation.current ||
        audio.current !== element ||
        active.current !== track.id
      )
        return;
      if (response.status === 409) {
        const body: unknown = await response.json();
        if (
          controller.signal.aborted ||
          token !== generation.current ||
          audio.current !== element ||
          active.current !== track.id
        )
          return;
        if (body && typeof body === 'object' && 'error' in body) {
          const detail = (body as { error?: { code?: string } }).error;
          if (detail?.code === 'prepared_media_invalid') {
            setError('This audio file is missing or damaged. Try playing the track again.');
            return;
          }
        }
      }
      if ([401, 403, 404].includes(response.status)) {
        const message =
          (await removedMessage(track, response.status, controller.signal)) ?? unavailable;
        if (
          controller.signal.aborted ||
          token !== generation.current ||
          active.current !== track.id
        )
          return;
        release();
        setError(message);
        if (response.status === 401) expired.current();
      }
    } catch {
      /* Keep the playback error when diagnosis is unavailable. */
    }
  }
  // Revalidate independently of the album view: buffered media must stop on loss
  // of access even while browsing another collection. Transient outages can retry.
  // Once a check has stopped the player (the entry was removed or access
  // is gone), checking stops too; pressing Play starts it again.
  const [checkRun, setCheckRun] = useState(0);
  const checkStopped = useRef(false);
  useEffect(() => {
    if (!current) return;
    checkStopped.current = false;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    let stopped = false;
    async function check() {
      const track = current!;
      const selected = streamCheck.current;
      const token = generation.current;
      try {
        const path =
          selected?.track === track.id
            ? selected.path
            : track.liveOnly
              ? undefined
              : musicTrackUrl(track);
        if (path) await checkPlaybackAccess(path, controller.signal);
      } catch (e) {
        if (
          controller.signal.aborted ||
          token !== generation.current ||
          selected !== streamCheck.current
        )
          return;
        if (isApiRequestError(e) && [401, 403, 404].includes(e.status)) {
          const message = (await removedMessage(track, e.status, controller.signal)) ?? unavailable;
          if (controller.signal.aborted || token !== generation.current) return;
          stopped = true;
          checkStopped.current = true;
          release();
          setError(message);
          if (e.status === 401) expired.current();
        } else
          setError(
            `Could not check music availability. ${requestErrorMessage(e)} Use Play to retry.`,
          );
      } finally {
        if (!controller.signal.aborted && !stopped) timer = setTimeout(check, 5000);
      }
    }
    void check();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [current?.id, checkRun]);
  async function play(track: QueuedTrack, renew = false, seek?: number) {
    clearTimeout(liveSeek.current);
    liveSeek.current = undefined;
    if (!renew) recoveredGrant.current = false;
    if (checkStopped.current) {
      checkStopped.current = false;
      setCheckRun((value) => value + 1);
    }
    const element = audio.current;
    if (!element) return;
    request.current?.abort();
    diagnosis.current?.abort();
    const controller = new AbortController();
    request.current = controller;
    const token = ++generation.current;
    claimMediaFocus('music');
    const changed = active.current !== track.id;
    active.current = track.id;
    selectMusicTrack(track.id);
    setError('');
    setState('Loading');
    const previousPosition =
      changed || element.ended
        ? 0
        : (seek ?? resume.current ?? (live.current?.offset || 0) + element.currentTime);
    const preference = getPlaybackPreference();
    const requested = preference.format;
    resume.current = undefined;
    if (changed || live.current) {
      live.current = undefined;
      pendingSeek.current = undefined;
      element.pause();
      element.removeAttribute('src');
      element.load();
      loaded.current = '';
      if (changed) {
        setPosition(0);
        setDuration(0);
      }
    }
    try {
      const route = await prepareLocalPlayback(controller.signal);
      if (token !== generation.current || audio.current !== element) return;
      let url: string, liveOffset: number | undefined, checkPath: string | undefined;
      const directFile =
        !track.liveOnly &&
        (requested === 'original'
          ? track.original
          : requested === 'high_bandwidth' &&
            ['audio/flac', 'audio/mpeg'].includes(track.mediaType));
      if (normalPlaybackAvailable() && !directFile) {
        streamCheck.current = { track: track.id };
        url = streamTrackUrl(track, requested, preference.bitrate);
        const head = await fetch(url, {
          method: 'HEAD',
          credentials: 'same-origin',
          redirect: 'error',
          signal: controller.signal,
          cache: 'no-store',
        });
        if (!head.ok)
          throw new ApiRequestError(
            head.status,
            `http_${head.status}`,
            head.status === 429
              ? 'The server is busy. Press Play to try again.'
              : 'Couldn’t open this audio. Try another playback format.',
          );
        const mediaType = head.headers.get('content-type');
        if (!mediaType || !element.canPlayType(mediaType))
          throw new Error('This browser can’t play this format. Try another playback format.');
        checkPath = head.headers.get('x-collector-playback-check') || undefined;
        if (head.headers.get('accept-ranges') !== 'bytes') {
          liveOffset = Math.min(
            Math.max(0, previousPosition),
            Math.max(0, (track.seconds ?? previousPosition + 1) - 0.05),
          );
          url = streamTrackUrl(track, requested, preference.bitrate, liveOffset);
        }
      } else {
        const canPlaySaved =
          !track.liveOnly &&
          (requested === 'original'
            ? track.original
            : requested === 'high_bandwidth' &&
              ['audio/flac', 'audio/mpeg'].includes(track.mediaType));
        if (!canPlaySaved)
          throw new Error(
            track.liveOnly
              ? 'Audio conversion isn’t available on this connection. Connect locally or allow remote audio playback.'
              : 'Audio conversion isn’t available on this connection. Choose Original to play directly.',
          );
        await checkTrack(track, controller.signal, renew);
        if (!element.canPlayType(track.mediaType))
          throw new Error(
            'This browser can’t play this format. Try another playback format or download the track.',
          );
        url = await playbackUrl(musicTrackUrl(track), controller.signal);
      }
      if (token !== generation.current || audio.current !== element) return;
      streamCheck.current = checkPath ? { track: track.id, path: checkPath } : undefined;
      setRouteLabel(
        requested === 'low_bandwidth' ? `Opus · ${preference.bitrate} kbps · ${route}` : route,
      );
      if (loaded.current !== url) {
        if (liveOffset !== undefined) {
          live.current = { offset: liveOffset, duration: track.seconds || 0 };
          setPosition(liveOffset);
          setDuration(track.seconds || 0);
        } else
          pendingSeek.current =
            previousPosition > 0 ? { element, position: previousPosition } : undefined;
        element.crossOrigin = 'anonymous';
        element.src = url;
        element.load();
        loaded.current = url;
      }
      await element.play();
      if (
        !controller.signal.aborted &&
        token === generation.current &&
        audio.current === element &&
        !element.paused
      )
        setState('Now playing');
    } catch (e) {
      if (controller.signal.aborted || token !== generation.current || audio.current !== element)
        return;
      element.pause();
      if (element.error) loaded.current = '';
      setState('Paused');
      setError(requestErrorMessage(e));
      if (isApiRequestError(e) && e.status === 401) expired.current();
      else if (isApiRequestError(e) && [403, 404].includes(e.status)) {
        const message = await removedMessage(track, e.status, controller.signal);
        if (message && !controller.signal.aborted && token === generation.current)
          setError(message);
      } else if (element.error && !streamCheck.current?.path)
        void diagnosePlaybackFailure(track, element, token);
    }
  }
  useEffect(() => {
    if (queue.playRequest && queue.playRequest === current?.id) void play(current);
  }, [queue.playRequest]);
  useMediaFocus('music', () => {
    if (audio.current && !audio.current.paused) pause();
  });
  function pause() {
    clearTimeout(liveSeek.current);
    liveSeek.current = undefined;
    generation.current++;
    request.current?.abort();
    const element = audio.current;
    element?.pause();
    if (element && live.current) {
      resume.current = live.current.offset + element.currentTime;
      element.removeAttribute('src');
      element.load();
      loaded.current = '';
    }
    setState('Paused');
  }
  function seekTo(value: number) {
    const element = audio.current;
    if (!element || !current) return;
    if (live.current) {
      setPosition(value);
      if (element.paused) {
        resume.current = value;
        return;
      }
      clearTimeout(liveSeek.current);
      liveSeek.current = undefined;
      liveSeek.current = setTimeout(() => void play(current, false, value), 180);
    } else
      try {
        element.currentTime = value;
        setPosition(element.currentTime);
      } catch {
        setError('This browser could not seek in the file.');
      }
  }
  function toggle() {
    const element = audio.current;
    if (!element || !current) return;
    if (!element.paused || state === 'Loading') pause();
    else void play(current);
  }
  function move(delta: number, automatic = false) {
    const track = queue.tracks[index + delta];
    if (track) void play(track);
    else if (automatic) setState('Queue finished');
  }
  useMusicMediaSession({
    track: current,
    audio,
    enabled:
      visible &&
      !!current &&
      active.current === current.id &&
      state !== 'Ready' &&
      state !== 'Queue finished',
    play: () => {
      if (current) void play(current);
    },
    pause,
    stop: release,
    previous: index > 0 ? () => move(-1) : undefined,
    next: index >= 0 && index < queue.tracks.length - 1 ? () => move(1) : undefined,
  });
  const pauseAction = state === 'Now playing' || state === 'Loading';
  const playbackStatus: PlaybackStatus =
    !current || state === 'Ready' || state === 'Queue finished'
      ? 'idle'
      : pauseAction
        ? 'playing'
        : 'paused';
  const playbackControls = useRef({ pause: () => {}, resume: () => {} });
  playbackControls.current = {
    pause,
    resume: () => {
      if (current) void play(current);
    },
  };
  useEffect(() => {
    registerMusicPlaybackController({
      pause: () => playbackControls.current.pause(),
      resume: () => playbackControls.current.resume(),
    });
    return () => {
      registerMusicPlaybackController(null);
      setMusicPlaybackState({ trackId: null, status: 'idle' });
    };
  }, []);
  useEffect(() => {
    setMusicPlaybackState({
      trackId: playbackStatus === 'idle' ? null : (current?.id ?? null),
      status: playbackStatus,
    });
  }, [current?.id, playbackStatus]);
  const prepareRequest =
    state === 'Now playing' &&
    !!current &&
    active.current === current.id &&
    normalPlaybackAvailable()
      ? selectTracksToPrepare(queue.tracks, queue.current, preference.format, preference.bitrate)
      : null;
  const prepareSig = prepareRequestSignature(prepareRequest);
  useEffect(() => {
    if (!prepareRequest || !prepareSig) {
      if (prepareController.current) {
        prepareController.current.abort();
        prepareController.current = undefined;
        lastPrepareSignature.current = '';
      } else if (playbackStatus === 'idle') {
        lastPrepareSignature.current = '';
      }
      return;
    }
    if (prepareSig === lastPrepareSignature.current) return;
    prepareController.current?.abort();
    const controller = new AbortController();
    prepareController.current = controller;
    lastPrepareSignature.current = prepareSig;
    void requestPrepareTracks(api, prepareRequest, controller.signal).then((ok) => {
      if (prepareController.current === controller) {
        prepareController.current = undefined;
        if (!ok && lastPrepareSignature.current === prepareSig) {
          lastPrepareSignature.current = '';
        }
      }
    });
  }, [prepareSig, playbackStatus]);
  useEffect(() => () => prepareController.current?.abort(), []);
  const audioElement = (
    <audio
      ref={bindAudio}
      crossOrigin="anonymous"
      preload="none"
      data-representation-id={current?.representationId}
      onLoadedMetadata={(e) => {
        setDuration(
          live.current?.duration ||
            (Number.isFinite(e.currentTarget.duration)
              ? (live.current?.offset || 0) + e.currentTarget.duration
              : 0),
        );
        const pending = pendingSeek.current;
        if (pending?.element === e.currentTarget) {
          pendingSeek.current = undefined;
          try {
            e.currentTarget.currentTime = pending.position;
          } catch {
            setError('Couldn’t resume from the saved position.');
          }
        }
      }}
      onDurationChange={(e) =>
        setDuration(
          live.current?.duration ||
            (Number.isFinite(e.currentTarget.duration)
              ? (live.current?.offset || 0) + e.currentTarget.duration
              : 0),
        )
      }
      onTimeUpdate={(e) => {
        if (loaded.current && !liveSeek.current)
          setPosition((live.current?.offset || 0) + e.currentTarget.currentTime);
      }}
      onPlay={(e) => {
        if (!e.currentTarget.paused) setState('Now playing');
      }}
      onPause={(e) => {
        if (e.currentTarget.paused && !e.currentTarget.ended && e.currentTarget.currentSrc)
          setState('Paused');
      }}
      onEnded={(e) => {
        if (e.currentTarget.ended) move(1, true);
      }}
      onError={(e) => {
        if (e.currentTarget.error && e.currentTarget.currentSrc && current) {
          if (
            !live.current &&
            remotePlaybackActive(musicTrackUrl(current)) &&
            !recoveredGrant.current
          ) {
            recoveredGrant.current = true;
            void play(current, true);
            return;
          }
          loaded.current = '';
          setState('Paused');
          setError('Playback failed. Press Play to try again.');
          if (!e.currentTarget.currentSrc.includes('/music-stream/'))
            void diagnosePlaybackFailure(current, e.currentTarget, generation.current);
        }
      }}
    />
  );
  // The dock stays mounted with the audio element inside it, so showing or
  // hiding the bar never interrupts playback. With nothing playing, a saved
  // queue shows only a small Resume button.
  const resumeButton = !visible && queue.tracks.length > 0 && (
    <div className="resume-queue" role="group" aria-label="Saved queue">
      <button
        onClick={() => {
          const track = current ?? queue.tracks[0];
          if (track) void play(track);
        }}
      >
        Resume queue ({queue.tracks.length})
      </button>
      <button
        onClick={() => {
          setShown(true);
          setExpanded(true);
        }}
      >
        Show queue
      </button>
    </div>
  );
  return (
    <>
      <section
        ref={dock}
        className="music-player music-dock"
        aria-label="Music player"
        hidden={!visible}
      >
        {audioElement}
        {visible && (
          <>
            {' '}
            {expanded && (
              <section
                className="music-queue"
                aria-label="Currently playing list"
                onKeyDown={(e) => {
                  if (e.key === 'Escape') {
                    e.stopPropagation();
                    setExpanded(false);
                    queueButton.current?.focus();
                  }
                }}
              >
                <header>
                  <div>
                    <h3>Currently playing</h3>
                  </div>
                  <button
                    onClick={() => {
                      clearMusicQueue();
                      setExpanded(false);
                      queueButton.current?.focus();
                    }}
                  >
                    Clear queue
                  </button>
                </header>
                {!queue.tracks.length ? (
                  <p>Add tracks from an album in the Library.</p>
                ) : (
                  <ol>
                    {queue.tracks.map((track, i) => {
                      const meta = [track.artist, track.album].filter(Boolean).join(' · ');
                      return (
                        <li
                          key={track.id}
                          aria-current={track.id === queue.current ? 'true' : undefined}
                        >
                          <button
                            type="button"
                            className="queue-track"
                            onClick={() => void play(track)}
                          >
                            <QueueArtwork
                              collectionId={track.collectionId}
                              artwork={track.artwork}
                            />
                            <span className="queue-track-text">
                              <strong title={track.title}>
                                {track.position}. {track.title}
                              </strong>
                              {meta && <small title={meta}>{meta}</small>}
                            </span>
                          </button>
                          <div className="queue-actions">
                            <button
                              type="button"
                              data-queue-move="up"
                              aria-label={`Move ${track.title} up`}
                              title="Move up"
                              disabled={i === 0}
                              onClick={() => {
                                const next = i - 1;
                                reorderMusicTrack(track.id, -1);
                                if (next === 0) {
                                  requestAnimationFrame(() => {
                                    const row =
                                      dock.current?.querySelectorAll('.music-queue li')[0];
                                    (
                                      row?.querySelector<HTMLButtonElement>(
                                        'button[data-queue-move="down"]:not(:disabled)',
                                      ) || row?.querySelector<HTMLButtonElement>('.queue-track')
                                    )?.focus();
                                  });
                                }
                              }}
                            >
                              ↑
                            </button>
                            <button
                              type="button"
                              data-queue-move="down"
                              aria-label={`Move ${track.title} down`}
                              title="Move down"
                              disabled={i === queue.tracks.length - 1}
                              onClick={() => {
                                const next = i + 1;
                                const last = queue.tracks.length - 1;
                                reorderMusicTrack(track.id, 1);
                                if (next === last) {
                                  requestAnimationFrame(() => {
                                    const row =
                                      dock.current?.querySelectorAll('.music-queue li')[next];
                                    (
                                      row?.querySelector<HTMLButtonElement>(
                                        'button[data-queue-move="up"]:not(:disabled)',
                                      ) || row?.querySelector<HTMLButtonElement>('.queue-track')
                                    )?.focus();
                                  });
                                }
                              }}
                            >
                              ↓
                            </button>
                            <button
                              type="button"
                              aria-label={`Remove ${track.title} from queue`}
                              title="Remove from queue"
                              onClick={() => {
                                removeMusicTrack(track.id);
                                requestAnimationFrame(() => {
                                  const buttons =
                                    dock.current?.querySelectorAll<HTMLButtonElement>(
                                      '.queue-track',
                                    );
                                  (
                                    buttons?.[Math.min(i, (buttons?.length || 1) - 1)] ||
                                    queueButton.current
                                  )?.focus();
                                });
                              }}
                            >
                              ×
                            </button>
                          </div>
                        </li>
                      );
                    })}
                  </ol>
                )}
              </section>
            )}
            <div className="dock-main">
              <div className="dock-track">
                {current?.artwork && (
                  <img
                    src={`/api/v1/collections/${current.collectionId}/assets/${current.artwork}/thumbnail`}
                    alt=""
                  />
                )}
                <p className="now-playing" role="status">
                  {current && (
                    <small title={[state, current.album, routeLabel].filter(Boolean).join(' · ')}>
                      {[state, current.album, routeLabel].filter(Boolean).join(' · ')}
                    </small>
                  )}
                  <strong title={current?.title}>
                    {current ? `${current.position}. ${current.title}` : 'Add tracks from an album'}
                  </strong>
                </p>
              </div>
              <div className="dock-playback">
                <div className="transport">
                  <button
                    aria-label="Previous track"
                    title="Previous track"
                    disabled={index <= 0}
                    onClick={() => move(-1)}
                  >
                    <DockIcon name="previous" />
                  </button>
                  <button
                    className="primary"
                    aria-label={pauseAction ? 'Pause' : 'Play'}
                    title={pauseAction ? 'Pause' : 'Play'}
                    disabled={!current}
                    onClick={toggle}
                  >
                    <DockIcon name={pauseAction ? 'pause' : 'play'} />
                  </button>
                  <button
                    aria-label="Next track"
                    title="Next track"
                    disabled={index < 0 || index >= queue.tracks.length - 1}
                    onClick={() => move(1)}
                  >
                    <DockIcon name="next" />
                  </button>
                </div>
                <label className="seek">
                  <span>{time(position)}</span>
                  <input
                    aria-label={`Seek in ${current?.title || 'track'}`}
                    type="range"
                    min="0"
                    max={duration || 0}
                    step="0.05"
                    value={Math.min(position, duration || 0)}
                    disabled={(!loaded.current && !live.current) || duration <= 0}
                    onChange={(e) => seekTo(Number(e.target.value))}
                  />
                  <span>{time(duration)}</span>
                </label>
              </div>
              <PlaybackFormatControl compact />
              <button
                className="dock-close"
                aria-label="Stop and hide player"
                title="Stop and hide player"
                onClick={() => {
                  release();
                  setExpanded(false);
                  setShown(false);
                  setError('');
                }}
              >
                ×
              </button>
              <button
                ref={queueButton}
                className="queue-toggle"
                aria-label={`Queue (${queue.tracks.length})`}
                title={`Queue (${queue.tracks.length})`}
                aria-expanded={expanded}
                onClick={() => setExpanded((v) => !v)}
              >
                <DockIcon name="queue" />
              </button>
            </div>
            {error && (
              <p role="alert" className="error dock-error">
                {error}
              </p>
            )}
          </>
        )}
      </section>
      {resumeButton}
    </>
  );
}
registerMediaSurface('music', MusicPlayer);
