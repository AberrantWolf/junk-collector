# Audio support and extra formats

## Supported audio

| Input or operation | Support | Limits |
| --- | --- | --- |
| FLAC and MP3 originals | Import, tags and covers, playback | No gapless or fidelity claims beyond the tested rates |
| Integer PCM WAV originals | 16/24-bit mono or stereo, 8–192 kHz; tags, covers, fingerprinting, FLAC extra format | Compressed, multichannel and RF64 WAV are not supported |
| 32-bit float WAV originals | Mono or stereo, 8–192 kHz, kept exactly; live FLAC/Opus or an Opus extra format | No FLAC extra format |
| WAV with trailing bytes after a complete data chunk | Original kept exactly; only the declared PCM is used, with a warning | Truncated files and invalid internal boundaries fail |
| Supported CD ranges → FLAC | Made in the background when asked for; output PCM is checked against the source | |
| CD ranges and FLAC/MP3/WAV originals → Opus 96/128/192 kbps | Made for an album, or on import if chosen | Lossy; digital sources are converted to 44.1 kHz stereo first. Presets are VBR targets, not exact bitrates |
| Opus originals | Not supported as an import format | |
| Whole-disc catalog verification | AccurateRip lookups where coverage exists | Encoding checks, structure checks and MusicBrainz identity do not prove a disc is correct |

Making an extra format can be cancelled and retried, and resumes after a restart.

When an import's **Make extra formats** step fails, its step card offers **Skip this
step** beside **Retry this step**; only optional steps (today, making extra formats) can
be skipped, and the server says which. Skipping stops the step's queued tracks and
deletes every extra format that step made for the album, including tracks that
succeeded, and any partial output. A track's copy that another request also asked for
(that one track, or another album request) stays. Originals are never touched, the
import no longer needs attention for that step, and the album plays from its originals.

## Extra formats

Every supported original plays without an extra format: the server converts CD audio,
WAV and the other originals to FLAC or Opus while it streams. A missing FLAC or Opus
copy is therefore not a problem, and albums are not flagged for it.

**Extra formats** lists the albums that have extra formats, with the space each
format uses. Filter by format, by what the copy was made for (one track, an album, a
bulk selection or the import setting), by copies that cover only some tracks, or by
albums with several Opus bitrates. Copies made before the reason was recorded say so.

- **Remove** takes an extra format off an album after a confirmation that shows its
  size, and deletes its files to free the space. Only copies this server made can
  be removed; files that came with the import (a FLAC and an MP3 set, for
  example) are originals and go only when the whole entry is removed. Those
  tracks play from the originals again, and the format can be made again later.
  The recipe and validation records of the removed copy stay in the archive.
- **Fix** opens a partly made format with **Finish** and **Remove**. Tracks that
  can't be made say why (for example, a 32-bit float WAV can't be saved as FLAC
  without changing it). Finish it, remove it, or accept it as it is in **Review**.
- **Add a format…** opens the tools described below for making extra formats.

An album's **Files** tab has the same controls for that album, one line per extra
format: how many of the album's tracks it covers and its size, **Finish** when
tracks can still be made, **Remove**, and **Stop** or **Retry unfinished tracks** while
or after it is made. Tracks that can't be made are listed with the reason. **Add a format** makes a new one for the whole album; when
the format can't be made (for example, no encoder is set up) it says why once.
If a disc has more than one set of original files, the tab asks which to use.

A format that covers only some of an album's tracks also appears in **Review** as
*An extra format is only partly made*. Accepting it keeps what worked.

## Make extra formats for one album or several

Configure the [external encoders](configuration.md#audio-encoders). On **Extra
formats**, choose **Add a format…**, then choose **FLAC** or **Opus** under **Extra format**; for Opus choose 96, 128 or 192 kbps VBR.
**Albums without Opus** uses the selected bitrate, so an album with a ready
96 kbps copy still appears when you ask for 128 kbps.

Open an album to choose its sources and make missing tracks, or select albums
and choose **Make FLAC extra formats** (or the Opus one). **Select all matching results**
includes albums on later pages, up to 10,000 at a time. If a disc has more than one
set of original files, open the album and choose which to use before starting.

The request is saved immediately and albums are planned in the background. Follow,
cancel or retry it in **Activity**; retrying returns failed albums to the queue.
Albums that need a choice of original files, or whose copies changed after the
request, are listed as needing you. While the server is rebuilding summaries, readiness filters may
be incomplete. An album with incomplete track coverage stays in the filter and
counts only its known tracks.

## Extra formats on import

Choose the music collection in the sidebar, then open **Settings → This collection
→ Import defaults** (collection Owners). Under **Opus extra format**, choose which
imports get one and the bitrate, and save. **CD and digital album
imports** includes digital-only FLAC, MP3 and supported WAV albums. Before
submitting an import, **Also save as** lets you keep that default, choose
another extra format or save nothing extra. With FLAC chosen, folders that
cannot get a copy, or need none because they already play as they are, are
imported without one; the check step says how many folders get a copy and
names the others; on a server with no FLAC encoder it says that no folder can
get one and the originals are kept. Some folders are only known to need none once their files
are read: an album whose tracks are all 32-bit float WAV is imported with its
originals only, and the finished import says why instead of reporting a
failure. An album with some float WAV tracks gets FLAC for the others.

Imports save the originals first and report the extra format separately. A missing
encoder, unsupported source or failed conversion leaves the originals saved and
the entry in **Review** under Needs you.

Extra formats can be downloaded and played by any client that supports their codec.
