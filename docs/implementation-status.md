# Implementation status

What the server currently does. Planned work is in [remaining work](remaining-work.md).

| Area | Implemented | Limits |
| --- | --- | --- |
| Collections | Create, list with entry and member counts, rename, permanently delete after a confirmation that lists what goes and any unfinished work (which an Owner can cancel); [operations](server-operations.md#renaming-and-deleting-a-collection) | Deletion is permanent, with no removed-but-restorable state; stored size and freed space are not shown |
| Preservation and inventory | Exact originals, physical and digital inventory, manual metadata authority, unknown-data retention, removal/restoration, reindex | No generic history pruning |
| Intake | Resumable browser uploads, configured inboxes, grouped package review, durable progress and recovery, explicit [inbox cleanup](inbox-cleanup.md) | |
| Games | DAT upload and activation, automatic identification | Finite [system/format list](game-identification.md) |
| Digital music | FLAC/MP3 originals, integer and float PCM WAV, tags and covers, on-demand FLAC/Opus playback and exports, file ordering and disc/track assignment | [Supported inputs](digital-purchases.md) |
| CD audio | Supported raw/CUE layouts, on-demand FLAC/Opus playback and exports, AccurateRip checks | [Audio support](audio-preparation.md) |
| Album matching | AcoustID/MusicBrainz suggestions with side-by-side review; optional AcoustID contributions | Suggestions only; contributions need a personal AcoustID key |
| Metadata and artwork | Automatic and manual authority, independent source and artwork choices, candidate history | |
| Review | Server-supplied reasons per collection type (level, sentence, ways out); Needs you · Working · Done recently, each with a count read under the list's own filters; one Needs you list of entries plus imports that never became one, with an "Also show nice-to-haves" switch; a reason filter grouped by collection type; a one-import filter that narrows every list and count; a batch import summary; disc numbering for grouped folders; row buttons for one-step fixes; entry rows open a fix panel beside the list (the entry page's strip, Identity parts and import history; other fixes open the entry page at their place), and a link on each row opens the entry page where its first reason is fixed; queue mode walks the list on the entry page | |
| Library and player | Progressive counts and pages, lazy tracks, artwork, search, queues, collection lists; light/dark appearance | [Read contract](layered-library-refresh.md), [player API](album-metadata-consumers.md) |
| Playback | Original, High Bandwidth (FLAC/MP3 originals or cached on-demand FLAC) and Low Bandwidth (cached on-demand Opus, default 128 kbps) modes; per-account format preference; progressive streaming, queue prefetching and bounded LRU cache without touching the archive | [Settings](configuration.md) |
| Media transport | Normal authenticated audio by default; optional [private](automatic-private-playback.md) or isolated [direct HTTPS](../deploy/container/media.md) media service | |
| Accounts and access | Passwords, passkeys, browser enrollment, collection roles, recovery/revocation, listener exposure controls | Administrators get no implicit collection access |
| Documents | PDF/text originals with browser previews | No server-side PDF rendering |
| Email receipts | Optional Proton Bridge [email intake](email-purchases.md) with receipt review | No Gmail |
| Backup and export | Stopped-server backup/restore, [portable export/import](archive-export.md), optional backup-age reminder | No scheduled backups |
| Packaging | AMD64/ARM64 container images, pinned install bundles | |

Trash Amp is a separate project with its own releases.

Not implemented: synchronized listening, AAC/ALAC/Opus originals, generic history
pruning, delta export, migration from other products, event push to clients, and
relay/advanced routing. See [remaining work](remaining-work.md).
