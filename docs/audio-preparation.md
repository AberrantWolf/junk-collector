# Audio support and conversion cache

## Supported audio

| Input or operation | Support | Limits |
| --- | --- | --- |
| FLAC and MP3 originals | Import, tags and covers, playback | No gapless or fidelity claims beyond the tested rates |
| Integer PCM WAV originals | 16/24-bit mono or stereo, 8–192 kHz; tags, covers, fingerprinting, FLAC/Opus playback and export | Compressed, multichannel and RF64 WAV are not supported |
| 32-bit float WAV originals | Mono or stereo, 8–192 kHz, kept exactly; on-demand FLAC/Opus playback and Opus export | No lossless FLAC export |
| WAV with trailing bytes after a complete data chunk | Original kept exactly; only the declared PCM is used, with a warning | Truncated files and invalid internal boundaries fail |
| Supported CD ranges → FLAC | Converted on demand via FFmpeg and stored in the conversion cache; cached FLAC output PCM is verified against the source | |
| CD ranges and FLAC/MP3/WAV originals → Opus (6–256 kbps, default 128 kbps) | Converted on demand via FFmpeg and stored in the conversion cache | Lossy; digital sources are resampled to 48 kHz as needed, preserving mono or stereo channels. Bitrate is a VBR target |
| Opus originals | Not supported as an import format | |
| Whole-disc catalog verification | AccurateRip lookups where coverage exists | Encoding checks, structure checks and MusicBrainz identity do not prove a disc is correct |

## On-demand conversion cache

The archive stores only original files, metadata, artwork and evidence. Playable
and downloadable FLAC or Opus copies are generated on demand with FFmpeg and kept
in a size-limited persistent conversion cache outside the archive (`[audio_cache]`
in `collector.toml`, defaulting to `<state>/audio-cache` and 5 GiB).

- **Progressive playback:** Playing a track that needs conversion starts streaming
  immediately while FFmpeg encodes in the background into the cache. Concurrent
  requests for the same track and format share one conversion instead of running
  duplicate encoders.
- **Range seeking on cached hits:** Once a track finishes converting, repeat plays
  and seeks are served directly from the cache with `Accept-Ranges: bytes` and
  ETags.
- **Lossless FLAC verification:** Before a converted FLAC is promoted into the
  persistent cache (or packaged into a download), the server validates its decoded
  PCM against the source audio.
- **Lookahead prefetching:** While playing, the player asks the server to
  pre-convert upcoming tracks in the queue at lower priority behind foreground
  playback (`tracks_ahead`, default 2).
- **Bounded LRU eviction:** When cache usage exceeds `max_bytes`, least-recently
  used entries that are not currently pinned by active streams or downloads are
  evicted automatically. Setting `max_bytes = 0` disables caching and streams
  conversions transiently without persisting them.

Administrators can view live cache usage, adjust the size limit and lookahead
count, or empty the cache after confirmation in **Settings → Server →
Performance**. See [configuration](configuration.md#playback-format-and-conversion-cache).

## On-demand downloads

- **Per-track FLAC:** Supported CD tracks, integer WAV tracks and music-album FLAC
  tracks offer a **FLAC** download link on the track list. Music albums repack the
  FLAC on demand with current album/track tags and available cover art without
  modifying the cached audio. Direct originals remain downloadable alongside them.
- **Whole-album ZIP:** An album's menu offers **Download album (FLAC .zip)** (or
  **.zip** for mixed/lossy albums) and **Download album (Opus 128k .zip)**.
- **Bulk collection export:** **Settings → This collection → Download albums**
  exports selected albums as FLAC/Original or Opus (64–256 kbps) ZIP archives,
  converting tracks through the cache on demand.

## Startup migration of older archives

Archives created by older versions that saved prepared FLAC or Opus extra formats
inside `captures/` are migrated automatically once at startup. Valid converted
files matching their current originals are moved into the conversion cache (or
discarded if caching is disabled, if they exceed the cache size budget, or if
their source fingerprint is stale). Legacy derivative files that fail validation
are left in place with a startup warning rather than silently deleted. Archive
originals, historical conversion recipes and recorded evidence are preserved
intact, and the catalog is rebuilt cleanly.
