# DVD archive intake source validation — 2026-11-11

Scope: the milestone 1 working tree based on `cac29e3`, with the [DVD intake
contract](../dvd-video-ingest.md). This is local source acceptance, without a
container publication or installation.

A real Chrome 156 journey on macOS used lsdvd 0.21 to inspect an unencrypted
NTSC DVD authored with FFmpeg and dvdauthor. The fixture has one four-second
title and two chapters. The journey created a Video collection, uploaded two
ISOs with a read map alongside one, checked the declared chapters, and compared
the downloaded original byte for byte. It ingested two DVD folders and a loose
ISO with a log from the inbox. It linked an independently preserved copy,
compared its declared layout with the original, checked the link after a
restart, and performed a guided preservation-only import. Desktop and
390-pixel screens were inspected; the journey checks horizontal overflow at
the narrow width.

Initial browser runs found a missing durable owner on bulk imports without
physical inventory. The import now retains its batch owner independent of
whether it creates a physical copy. The access regression also exposed an
audio availability lookup for a removed Video entry; the entry presentation
now skips listening checks for removed entries.
Early browser fixture runs also needed a UDF filesystem for libdvdread and
updated select locators. Those failed runs are not counted as acceptance.

The final DVD build passed the Chrome journey and the focused Rust tests for
preservation, private evidence, collection browsing, copy links, and
interrupted inspection scratch recovery. Nearby Rust unit, collection type,
processing contract and HTTP tests passed. Formatting, Clippy, architecture,
API contracts, web type checking/build, and web models passed.

Chrome smoke, browse, intake review and Work history passed on nearby builds.
Work history passed on rerun after fixture shutdown and port reuse failures.
Intake review passed on rerun after a timeout while other validation was
running. The full workspace run was superseded by focused checks after
source changes; the full browser matrix and native container qualification
were not completed.

The fixture is small and authored locally. It does not qualify commercial or
protected discs, capture from a physical drive, a DVD-sized throughput target,
browser video playback, decoding, or menus.

## Follow-up review

Added regression coverage for an interrupted inbox copy whose source changes
without changing size. The staging job rejects it and leaves the archive
unpublished. Restoring the source and retrying preserves the verified bytes.
Existing inbox cleanup and staging tests passed. A replacement interrupted
after its archive commit remains hidden from capture listing and download
until the active entry switches to it.

The expanded Chrome journey passed with overlapping ISO stems, an unrelated
inbox symlink, and a supplied-copy edit kept in place while inspection runs.
Smoke and shared intake review passed, including the 31-album inbox fixture.
Parser and subprocess tests passed for malformed maps and bounded tool
output. The HTTP suite, Clippy, web checks and API contract
checks also passed.

The local Docker daemon was unavailable. Older reader diagnostics were
covered with a parser fixture based on the
[Debian lsdvd source](https://sources.debian.org/src/lsdvd/0.17-1/oxml.c/).
The [GNU ddrescue format](https://www.gnu.org/software/ddrescue/manual/ddrescue_manual.html#Mapfile-structure)
defines the map status and block rows used in the parser tests. The review
did not rerun the full workspace or browser matrix.
