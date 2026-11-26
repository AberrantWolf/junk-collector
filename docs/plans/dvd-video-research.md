# DVD-Video preservation, identification and playback

Investigation, 2026-11-11. Discussion material for the deferred video capability in
[HL-13](remaining-work.md#concrete-follow-ups). This records observations and recommendations;
it makes no architecture decision or implementation assignment. Scope: DVD-Video,
including episodic and commercial discs. DVD-Audio, HD DVD, Blu-ray and optical-drive
automation are separate questions.

**Recommendation:** preserve a complete disc image when possible, identify the disc
from its control files plus a disc catalog, and support two consumption modes from the
same archive. Linear title playback and offline viewing are feasible with existing tools.
Original menus are feasible in a browser too, but need a DVD navigation session alongside
the media stream. Start by evaluating both against the same tricky discs; don't infer
menu compatibility from a successful title conversion.

## Getting an archive

| Source or objective | Best fit to evaluate | What it preserves and what to record |
| --- | --- | --- |
| Clean unencrypted disc | Logical sector image with [GNU ddrescue](https://www.gnu.org/software/ddrescue/manual/ddrescue_manual.html#Optical-media), 2048-byte blocks, and a mapfile | The readable logical volume including IFO/BUP, VOBs, menus, filesystem layout and any DVD-ROM extras. An ISO here is a logical image, not a capture of physical modulation, ECC or all lead-in/security data. |
| Preservation first, especially protected or troublesome media | [Redumper](https://github.com/superg/redumper), on a supported drive; retain image, logs and relevant sidecars | Supports DVD image capture, refinement and CSS key extraction/recovery ([DVD implementation](https://github.com/superg/redumper/tree/main/dvd)). Test which drive/tool combinations actually produce repeatable images and what CSS evidence they expose. A sector image from a general block copier may still be encrypted and lack drive-side information. |
| Playable whole-disc backup | Compare [dvdbackup mirror mode](https://manpages.debian.org/testing/dvdbackup/dvdbackup.1.en.html) with a MakeMKV full-disc DVD ISO backup (reported in the [MakeMKV support forum](https://forum.makemkv.com/forum/viewtopic.php?t=41746); confirm the installed version and workflow) | A complete decrypted VIDEO_TS retains original encoded movie/menu assets and control files without re-encoding. A folder mirror doesn't preserve original sector layout or necessarily DVD-ROM extras. An ISO made by a backup tool can also differ from the pressed logical image. Verify first play, menus and representative titles. Record decryption, changed files/layout and failures as separate evidence. |
| Recovery | ddrescue mapfile, retries with the same geometry, a second compatible drive if needed | Unreadable sectors or filler are explicit gaps. A digest identifies the captured bytes; a second agreeing read or a compatible reference adds confidence. A parseable image and successful playback sample don't establish complete capture. |

On a trusted capture machine, an example for an unencrypted disc on Linux is
`ddrescue -n -b 2048 /dev/sr0 disc.iso disc.map`, then
`ddrescue -b 2048 -r 3 /dev/sr0 disc.iso disc.map` for recovery with the same map.
Confirm the source device and volume extent before running. These commands weren't
run here. Preserve the original image, read extent, error state, tool version and
digests. Store a decrypted or repaired version separately if needed for usability,
with a link to the source and its transformation. If a complete VIDEO_TS directory
is the supplied original, preserve that original package and its inventory.
[libdvdcss](https://www.videolan.org/developers/libdvdcss.html) is the VideoLAN
CSS mechanism; FFmpeg's DVD demuxer doesn't implement decryption itself. Validate
offline playback after removing the physical disc; successful reads from the drive
alone don't establish that the archived artifact is playable. Evaluate CSS and
GPL packaging separately from the unencrypted ingest path.

A per-title MakeMKV remux retains selected original streams without re-encoding
and is useful as a derivative, but disc menus, VM behavior and unrelated files
need the whole-disc archive. [MakeMKV's change history](https://www.makemkv.com/download/history.html)
documents why a second scanner is useful on structurally protected and malformed
discs. FreeMKV's [Rust library](https://github.com/freemkv/libfreemkv) and
[CLI](https://github.com/freemkv/freemkv) are promising comparison tools for
capture, recovery and extraction. Their claimed DVD/CSS support and damage
handling need fixture checks; they are not evidence of an interactive DVD VM.

## What can be identified automatically?

The disc's own metadata is enough to inventory it. The volume label, optional
disc text, IFO structure, title and chapter layout, angles, and audio/subpicture
attributes are useful. There is no reliable required movie title, UPC, release
identity, episode numbering or semantic track label. Menu text can be baked into
video and button graphics. Equal-length episodes, commentary in the same
language, a play-all title sharing episode cells, and misleading volume labels
are normal cases for review. A box barcode identifies packaging and can point to
multiple discs.

| Evidence or provider | Practical use and limit |
| --- | --- |
| [TheDiscDb](https://thediscdb.com/about) | Best starting point for *disc-to-title mapping*: community labels for films, cuts, episodes, extras, and sometimes chapter/track details. Its [DVD ID source](https://github.com/TheDiscDb/web/blob/6a46d65e615cb831f9394dde446d109b05018ee6/code/TheDiscDb.Core/DiscHash/DvdDiscId.cs) explicitly implements libdvdread-compatible IFO MD5 (manager IFO plus up to nine VTS IFOs). Also has a separate Matrix256 path/size fingerprint and legacy format-specific Disc Hash. None proves VOB byte identity. A pressing can appear in multiple packages. |
| [TheDiscDb API source](https://github.com/TheDiscDb/web/blob/6a46d65e615cb831f9394dde446d109b05018ee6/code/TheDiscDb/Endpoints/DiscLookupEndpoints.cs) and [MIT data repository](https://github.com/TheDiscDb/data) | Try the REST disc-ID lookup first, and evaluate a versioned local data index as a fallback. The legacy hash uses a different scheme; never query it with the IFO MD5. Compare provider source coordinates, segment map and duration with a fresh local scan before assigning labels. BluForge already demonstrates [MakeMKV + TheDiscDb](https://github.com/JohnPostlethwait/BluForge), useful as workflow prior art. |
| [Redump](https://redump.org/disc/68932/) | Useful reference where a matching DVD is cataloged and the dump representation agrees. Compare same geometry, hash scheme and encrypted/decrypted form. No evidence here for general film/TV coverage or episode mappings; an exact catalog hit verifies only the covered bytes. |
| [My Movies](https://kb.mymovies.dk/KnowledgebaseArticle50063.aspx) and [Microsoft DVD ID](https://learn.microsoft.com/en-us/windows/win32/api/strmif/nf-strmif-idvdinfo2-getdiscid) | Commercial-disc lookup exists. My Movies documents disc ID, its own archive Online ID, barcode and title searches, but no direct private-individual API access and restrictions on third-party apps. Don't depend on it. Microsoft's filesystem-derived 64-bit identifier is yet another namespace, different from libdvdread's IFO MD5. |
| [TMDB](https://developer.themoviedb.org/docs/finding-data) | Work/series/episode metadata and artwork via title/year or external IDs; useful after disc lookup or a user confirms a match. It doesn't assign DVD title numbers to episodes. Check provider terms and attribution before shipping. |

Read-only spot check on 2026-11-11: the public
[data revision](https://github.com/TheDiscDb/data/tree/c3ac87ea8ad26df3316e685a854f2e7adc584343)
has a DVD entry for *13 Going on 30*. Its
[disc-ID request](https://thediscdb.com/api/discid/C452D1BF79D6E3B8EDD03C1D443EA196)
returned HTTP 200, one release/disc record and 37 title records. The DVD entry
for *Bakugan Battle Brawlers*, Volume 1, maps source titles 02–06 to episodes
1–5 (all 22:08) in the first five episode rows inspected. Its published disc
ID and legacy hash both returned HTTP 404 from the live API. A synthetic all-zero ID also returned 404. This shows that
the public data and the live service can differ. It does not estimate hit rate
or validate deriving the identifier from either physical disc.

For an unmatched disc, use volume label, filename and optional packaging
barcode to suggest a work, then propose title groups from chapters, durations,
ordered cell maps and overlaps. Similar durations and sequential title numbers
don't establish episode order. An optional later investigation could evaluate
OCR on menu stills or speech-language detection on samples; either adds clues
and neither supplies an edition catalog. Let the user confirm or correct a
pre-filled mapping in one pass. Keep confirmed facts separate from future
provider refreshes. No hit should block cataloging the archive or inspecting it.

## Watching the disc as a disc

[libdvdread and libdvdnav](https://www.videolan.org/developers/libdvdnav.html)
provide ISO/DVD structure reads and the DVD VM. The VM runs authored programs,
maintains registers, handles button input, stills, chapter jumps and angle
selection, and emits playback/navigation events. The VOBs carry MPEG program
streams and NAV/subpicture data. Concatenating VOBs can include the wrong
cells or angles and skip authored control flow. A browser video element can
render compatible media, but has no DVD VM, menu interaction or standard
ISO/VOB playback contract. [MSE](https://developer.mozilla.org/en-US/docs/Web/API/Media_Source_Extensions_API)
with H.264/AAC in fragmented MP4 is a common delivery baseline.

| Approach | Fit |
| --- | --- |
| [webdvd](https://github.com/benjaminpjones/webdvd/tree/acf0b48190d8e2fd671eb571e599fa65e991f8f3) | Closest reference: Rust server, FFmpeg, TypeScript, libdvdnav/libdvdread compiled to WASM, and a canvas layer for original menu button highlights. Reads IFOs and a sparse map of menu NAV sectors while streaming video separately. Treat it as a prototype: its README describes empty title VOBs in the VM (skipping some autoplay intros), bounded sector-range reads and incomplete subtitle/angle controls. A real VM in WASM is encouraging; these shortcuts don't establish faithful playback. |
| Native VM, browser controls and media | Best candidate to test for fidelity: an isolated server session runs libdvdnav against the actual archive and follows its block stream. The browser sends remote/keyboard/touch controls and receives state plus a low-buffer media stream. [LibVLC's DVD navigation API](https://videolan.videolan.me/vlc/master/group__libvlc__media__player.html) and desktop VLC provide a comparison player. Check whether a headless libVLC worker can expose useful output, or whether a direct libdvdnav worker gives better control. Neither is a ready-made web integration. |
| [Open Video Menu](https://github.com/tyson133-prog/openvideomenu) | Early alternative for menus alongside prepared video: importer, declarative menu/program format and web renderer. It translates disc behavior and carries a list fallback. Worth comparing if menu-like offline viewing matters; it isn't executing the original DVD live and disc compatibility still needs testing. |

For native session playback, menu background video and sound alone aren't
enough: render/composite subpictures, palette, selected/activated highlight
and hit regions; keep them in sync with video time, aspect ratio and VM
state. Keep navigation independent per viewer. Use media generations so a
delayed segment or button from the old menu can't win after a jump. Compare
short-buffer MSE/fMP4 against WebRTC if buffering makes menus sluggish; ordinary
buffered HLS is better suited to linear viewing. Measure click-to-picture latency,
including menus that animate, loop or wait indefinitely. Validate play-all and
post-title returns, audio/subtitle switches and angle branches. If the browser
session can't reproduce a disc, offer the title list and an authorized original
for a native player. No claim here that all menus work.

## Watching a title without a DVD player

**Inventory first.** A bounded libdvdread IFO scan (with [lsdvd](https://manpages.debian.org/testing/lsdvd/lsdvd.1.en.html)
as a diagnostic comparison) can enumerate DVD title number, VTS/PGC and chapter
coordinates, angle count, cell ranges, declared audio and subpicture languages,
roles and properties. Bind rows to the source revision. Record declared
properties separately from streams actually observed. FFmpeg or HandBrake
should probe a selected logical title, never a convenient standalone VOB.
Packet/substream IDs and logical track numbers can differ by PGC and presentation
mode; scanner indexes are not stable identifiers across tools. A deeper read can
verify duration and stream presence after the fast scan. Preserve unknown
language, alternate cuts, shared cells and conflicting observations for review.

**Make ambiguous cases easy to review.** A title table can suggest movie,
episode, play-all, extra, or duplicate from local and provider evidence. Offer
start/middle/end thumbnails, a short preview from any selected chapter, and
audition for each audio track. Show codec, channels and language as declared or
observed, plus commentary/accessibility/forced indications when known. Offer
subtitle previews with cues and let the user set the default audio, keep extra
tracks, select forced subtitles, change episode order or split a play-all by
chapter range. A matching language by itself doesn't identify a dub versus a
commentary track. A forced subtitle may be flagged inside a full bitmap track
or come from a separate sparse track. The preview and export should resolve the
same selected angle and stream coordinates.

**Play now and prepare for offline separately.**

- [FFmpeg's dvdvideo demuxer](https://ffmpeg.org/ffmpeg-formats.html#dvdvideo)
  reads logical sequential titles from a block device, ISO or VIDEO_TS. Select
  title/chapter range and angle (or PGC/PG when appropriate); use explicit track
  maps and optionally `-preindex 1` for measured chapter times on an image.
  Menu asset extraction is best effort; it doesn't run an interactive menu.
  The installed FFmpeg 8.1.2 reported `Unknown format 'dvdvideo'` despite
  returning exit status 0 for the help command. The repository's default
  container uses [Bookworm FFmpeg 5.1](https://packages.debian.org/bookworm/ffmpeg),
  older than the [upstream DVD demuxer](https://ffmpeg.org/pipermail/ffmpeg-devel/2024-March/322557.html).
  Select a supported build with both DVD libraries and GPL enabled, and probe
  the actual demuxer list and fixture in packaged runtimes.
- [HandBrakeCLI](https://handbrake.fr/docs/en/latest/cli/command-line-reference.html)
  is a practical second implementation for machine-readable scans
  (`--json --scan --title 0`), previews and batch conversion. It has DVD title,
  angle, chapter range, audio and subtitle options and cadence/deinterlacing
  filters. MakeMKV robot mode is a useful optional diagnostic and remux path
  on difficult discs. Preserve the differences between tools' title IDs and
  filtering rules, and confirm behavior on both common and awkward discs.
- Serve a selected title as a browser-compatible stream on demand or prepare
  a reusable H.264/AAC MP4 with a chapter index and normal byte-range playback.
  Use a tested offline profile that plays without the archive, network or DVD
  VM. Retain display aspect ratio; use deinterlacing or inverse telecine only as
  warranted. For selectable text, supply WebVTT from verified OCR or an external
  text source. DVD VobSub is bitmap: render it separately, preserve it in an
  optional MKV derivative, or burn a selected track into a browser/offline
  profile. [HandBrake subtitle guidance](https://handbrake.fr/docs/en/latest/advanced/subtitles.html)
  describes the bitmap and forced-track limitations. Verify audio/subtitle
  switching and offline availability on each supported client.

## What to test before choosing an architecture

1. **Archive and identify.** Capture twice and compare a clean disc; retain
   failure evidence for a damaged disc and test a CSS disc with the drive
   disconnected afterward. Include a known TheDiscDb match, an unknown disc,
   a reused mastering and a multi-disc release. Report exact-pressing hit
   rate separately from correct title mapping and complete byte verification.
2. **Extract and preview.** Use a film and an episode set with both play-all
   and single titles, same-language commentary, forced bitmaps, and a
   multi-angle or branching disc. Compare title/episode mapping, chapter
   boundaries, track/angle selection and the finished offline file against
   a native DVD player. Check PAL and NTSC/cadence, widescreen and 4:3.
3. **Menus.** Start with a synthetic [dvdauthor](https://manpages.debian.org/testing/dvdauthor/dvdauthor.1.en.html)
   fixture where expected jumps are known. Compare webdvd and a native VM
   worker on actual archives: first play, animated menu, directional and
   touch input, chapter choice, return from a title, concurrent independent
   viewers, A/V sync and cancellation. Measure startup, menu response,
   sustained resource cost and restart behavior on intended hosts.

For the architecture discussion, use [source-bound evidence](decisions/0006-source-bound-evidence-and-coverage.md),
[manual authority](decisions/0007-manual-metadata-authority.md), and
[playback delivery](decisions/0014-playback-delivery-separate-from-integrity.md)
as boundaries. Capture, deep scans and offline conversion are candidates for
cancellable background Jobs; live playback is a separately bounded session.
A saved title or track selection should survive refreshed metadata and playback
format changes. Read the archive under current authorization and avoid raw
sector reads in ordinary catalog queries. There is no DVD implementation or
hardware/browser playback qualification in this investigation.
