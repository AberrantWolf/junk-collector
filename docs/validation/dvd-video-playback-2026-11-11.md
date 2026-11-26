# DVD title playback source acceptance — 2026-11-11

An Apple Silicon macOS source build used a native FFmpeg/FFprobe 8.1.2 pair
built with the [container decoder configuration](../../Dockerfile) and the
local libdvdread, libdvdnav and x264 libraries. The distribution tool lacked
`dvdvideo`. An initial narrow build also exposed an upstream link dependency
on the language table and a runtime requirement for MPEG program-stream
probing. The decoder configuration includes those dependencies.

The [browser journey](../../web/tests/dvd-ingest.mjs) authored an unencrypted
NTSC DVD with two chapters, independent picture colors, two English AC-3
tracks with different tones, and a DVD bitmap cue. It read the same fixture
as an ISO and a `VIDEO_TS` folder. Chrome played the chapter selected in
the library and jumped to the expected green picture on a second playback.
A live audio switch kept the current chapter. A decoded sample from the requested second track measured the expected
1,760 Hz. The selected bitmap cue was visible during its authored interval
and cleared. The off sample retained the green picture. A 600 ms preview
request produced a bounded clip. This fixture checks cue presence and
clearing. Frame-exact cue onset remains unqualified.

The journey played an authorized MP4 with byte ranges, kept the DVD video
element running while the Library was open, and returned to the expanded
stage. It checked narrow controls at 390 pixels and desktop transport
visibility. Video took over Media Session, released active music, and left
music paused until it was explicitly resumed from the saved position. A named
selection retained its chapter and audio choice after stopping the server,
rebuilding the catalog and restarting. A viewer could watch but could not save a selection. Revoking the collection
grant released the viewer's media element.

A separate authored PAL fixture produced 720 × 576 interlaced MPEG-2 at
16:9. The same native build decoded the folder to progressive H.264 while
retaining the aspect ratio. This was a decoder check.

To rerun the browser journey with the native decoder available, build the web
assets and server, then run in the [permitted browser context](../testing.md):

```sh
COLLECTOR_TEST_DVD_PLAYBACK=1 \
  COLLECTOR_DVD_FFMPEG=/path/to/ffmpeg \
  COLLECTOR_DVD_FFPROBE=/path/to/ffprobe \
  node web/tests/dvd-ingest.mjs
```

The fixture uses FFmpeg, FFprobe, dvdauthor, spumux, lsdvd and an ISO
authoring tool. The Docker daemon was unavailable for this run. Linux image
execution, Safari, multi-angle DVD behavior, commercial navigation patterns
and damaged or protected captures remain in [open qualification](../remaining-work.md).
