# Watch video from a Video collection

Select a Video collection and open **Video archives**. Open a saved ISO or
`VIDEO_TS` folder and choose a title, start chapter and end chapter. The title
table comes from the [archive inspection](dvd-video-ingest.md). If the archive
was saved without inspection, a curator can inspect it in Imports. An archive
can be watched before it has a catalog title or a physical copy attached.

**Preview** plays up to 18 seconds from the first selected chapter. **Watch**
plays the selected range. Choose an audio track, subtitle track and angle
where available. Track choices come from the decoder's stream IDs for that
source and range. Two tracks can have the same language. Selecting a bitmap
subtitle track renders its authored cues into the picture. A curator can
**Save selection** under a name to use those coordinates and track defaults
again. Related whole-disc copies have their own title tables and selections.

A compatible MP4 or WebM opens in the same player. The browser decodes the
stored file, so available codecs depend on the browser. A supplied encoded
file can be preserved through explicit intake with **Save originals only**.

## Play while browsing

Music has a dock when a track is active or paused. **Queue** opens the
account's personal music queue. A waiting queue uses the header when there is
no music dock. A fresh page load is quiet.

Opening the title picker leaves music playing. Starting a preview or video
pauses music and saves its position in the tab. The video controls take over.
Watch can continue in a small player while you browse elsewhere. **Expand**
returns to the archive. A short preview closes when it finishes or you leave
its archive. Closing video releases the decoder and leaves **Resume music**
available. You can also choose a track directly from the queue while watching
to switch to music. Video positions for recently watched sources can be
resumed in the same tab. Closing the tab ends playback.

The watch screen has its seek controls under the picture. **Chapters** opens
a list of jumps within the selected range. **Audio & subtitles** opens track
choices. A stream change restarts delivery at the current title position
using that chapter's start as its reference. The displayed DVD timeline uses
declared chapter lengths and can differ from the decoded timeline.

## Runtime

The container build includes a dedicated FFmpeg and FFprobe with
`dvdvideo`, libdvdread, libdvdnav and libx264. For a native installation, use
a matching pair of binaries from such a build. Set `encoders.dvd_ffmpeg` and
`encoders.dvd_ffprobe` to their paths, or supply `COLLECTOR_DVD_FFMPEG` and
`COLLECTOR_DVD_FFPROBE`. If unset, Collector looks for `ffmpeg` and `ffprobe`
on PATH. `ffmpeg -demuxers` should list `dvdvideo`. The Video archive
inspection uses lsdvd independently.

DVD playback requires a browser that accepts H.264/AAC fragmented MP4 through
Media Source Extensions. Saved file playback uses the browser's file support.
Video on the authenticated connection follows the deployment's existing
ordinary media connection setting. The separate audio delivery service has
its own authorization and supports audio.

## Boundaries

- Application policy authorizes a capture and representation, checks visibility
  for every DVD member the native reader can open, and resolves declared
  title/chapter bounds and exact decoder track IDs. The browser-facing title
  catalog omits capture evidence. Read authorization applies on client-only
  listeners. Curation authorizes saving named selections.
- Store opens a temporary named view of the authorized source files at their
  recorded lengths. The view uses the original immutable storage paths.
  Creating the view does not copy or hash the disc. The FFmpeg adapter
  accepts local input and writes fragmented MP4 to a pipe.
- The authenticated HTTP adapter uses the same bounded process output,
  disconnect cleanup and access rechecks as live audio, with separate DVD
  admission limits. The browser caps how far it appends ahead and discards
  older buffers. Pause, a superseding seek or a track change cancels the
  previous DVD request. A fresh request starts at a chapter and decodes to the
  selected offset. Stored files use authenticated byte ranges.
- The shared browser coordinator grants playback ownership to one adapter at
  a time. It uses the existing music queue and playback routes. The video
  element stays mounted when switching between the watch screen and compact
  player. One Media Session binding owns media keys and playback metadata.
- A saved DVD selection is a revisioned, capture-owned record with a stable
  ID, the exact representation, a label and source coordinates. Archive
  publication and command receipts retain it independently of any stream.
  The playback probe rechecks its choices before opening a stream.

Original menu navigation, forced-only subtitles, video encoding for offline
use and Blu-ray belong to the [later milestones](dvd-video-milestones.md).
See [remaining qualification](remaining-work.md) for real discs and browsers.
