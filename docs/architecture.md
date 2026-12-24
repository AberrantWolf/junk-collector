# Architecture

Junk Collector is one Rust server (`collector-server`) with an embedded
React/TypeScript web UI. It stores collections in a portable on-disk archive and
keeps derived and private state in local SQLite. This page covers what a new
contributor needs to know before changing a subsystem. Feature-level behavior
lives in the guides linked at the end; proposed (unreviewed) design decisions are in
[decisions/](decisions/README.md).

## Crates and layering

| Crate | Owns | Must not depend on |
| --- | --- | --- |
| `collector-core` | Typed IDs, portable records, errors | HTTP, filesystem, database, GUI, devices |
| `collector-api-types` | Serializable read DTOs shared with clients | Services, storage, transport |
| `collector-modules` | Game and music schemas, interpretation, eligibility, result validation | Provider requests, scheduling |
| `collector-app` | Use cases, authorization, metadata authority, workflow policy, ports | Concrete adapters |
| `collector-store` | Archive publication, SQLite catalog and private state, recovery | GUI, server |
| `collector-providers` | Bounded HTTP clients, catalog/DAT parsing, mail, encoder processes | Store, server, GUI |
| `collector-server` | Listeners, routers, HTTP handlers, workers, embedded web assets | — |
| `collector-media` | Isolated audio delivery over a local socket, read-only archive access | App, store, providers |
| `collector-client` | Enrolled transport, endpoint trust, offline cache | Server storage |
| `collector-cd-identity` | Standalone CD capture naming tool | — |
| `junk-libs-pcm` | Streaming PCM decoding/adaptation for FLAC, MP3, WAV | Collector crates |

The rules:

- Application services own policy (who may do what, when work is eligible,
  which metadata wins). Adapters own mechanisms behind ports. HTTP handlers call
  application services, never the Store directly.
- Frontends do not reimplement domain logic, importers or authorization.
- Parsing, hashing, decoding, normalization and audio algorithms go in narrow
  shared crates. Most live in the sibling [`junk-libs`](https://github.com/AberrantWolf/junk-libs)
  workspace, pinned by Git revision in `Cargo.lock`; no sibling checkout is
  needed to build. When extracting shared code, check the other consumers of
  that crate. Do not copy application orchestration from older projects.
- Blocking storage and CPU work runs outside async executor threads.
- If a new capability has no natural owner in this table, decide where it goes
  before writing it.

`python3 scripts/check_architecture.py` enforces the crate dependency directions,
rejects `state.store` use in `collector-server` handlers, and checks relative
links in the docs.

## Data model

A collection holds either games or music and is bound to the module that owns
its type. Inside it, these identities are separate Rust newtypes and never
interchangeable: item, specimen (a physical copy), component, carrier, capture,
representation, package file, asset, evidence, processing observation, snapshot
and recipe. Paths and SQLite row IDs are never identity.

- An item can exist without files (inventory, wishlist) and a capture can exist
  without an item (an unidentified dump).
- Ownership, possession, wishlist, loans and disposal are independent facts. A
  sale or loan never deletes archived bytes; removal is a tombstone.
- Permanent deletion is a separate, confirmed action. A removed entry can be
  deleted entirely: its item, capture, asset, evidence, recipe and metadata
  folders, its unshared analysis results, and its catalog and private rows
  (imports, jobs, history), plus the placeholders of entries merged into it. Its
  id is recorded so it can't be published again. Alternatively, chosen originals
  of an entry that stays can be deleted, optionally with the copy records only
  they came from; the entry then gets a new revision. Snapshots, list entries
  and analysis results another dump shares are kept, as are ids in
  a surviving entry's metadata lookup history and evidence owned by a merged
  placeholder. Originals and covers an older archive kept inside the entry's
  folder go with it, as do that entry's schema migration markers (startup
  checks each marker's entry exists, so they are removed first). An entry
  whose folder still holds another entry's files can only stay removed.
- A publication-group manifest names the exact revision files committed together
  atomically, and is checked when the archive loads. Deleting any of those
  files trims them from the manifest (and scrubs legacy decision payloads) or
  removes the manifest once no surviving members remain.
- Importing a dump does not invent a physical copy unless the user confirms one
  (guided physical imports default to one owned copy). Digital purchases create
  no specimen.
- Module data is stored as a lossless raw JSON envelope. Known schemas are parsed
  into module-owned views; unknown fields and newer or unsupported schemas are
  preserved and round-trip unchanged. Older schemas migrate one version at a
  time. Being readable and being writable are separate checks: an item whose
  module is missing stays readable but cannot be edited.
- Manual metadata and artwork choices override provider data and survive
  refreshes. Provider results are candidates or observations until accepted.

## Archive and storage

The archive is a readable directory tree of TOML manifests, immutable revisions,
original files, assets and JSON evidence. It holds no credentials or grants:

```
collections/<name at creation>--<collection-id>/
  collection.toml
  collection_names/<collection-id>/revisions/<n>/...   (after a rename)
  items/<title>--<id>/revisions/<n>/...
  captures/<id>/revisions/<n>/...
  captures/<id>/payload/<representation-id>/<original package paths>
  assets/<id>/payload/original.<ext>, thumbnail.png
  evidence/<id>/revisions/<n>/...
```
Older archives may also contain legacy `works/` and `editions/` directories,
which are left untouched on disk and ignored during catalog rebuilds.

Two SQLite databases sit beside it on local disk (even when the archive is on a
NAS):

- **Catalog**: a rebuildable projection of the archive for browsing and search.
  On startup it is reused if its checkpoint matches the archive's metadata file
  observations; otherwise it is rebuilt from the archive. `reindex` forces a
  rebuild.
- **Private state**: accounts, credentials, grants, durable Jobs, command
  receipts, pending uploads and mail settings. This cannot be rebuilt from the
  archive.

Schema version constants live in `collector-store`.

### Writes and recovery

- One archive writer owns staging, journals and publication. The rename of an
  immutable revision directory is the commit point.
- On startup, interrupted publications are settled before any new write is
  accepted. Unknown staging is kept, not deleted.
- Each permanent deletion of an entry, or of chosen files of one, has one
  row in `private.pending_deletes` (`kind='item_run'`) holding its plan and its phase. The row is
  the only record of where it stands, and every caller decides from it. Each
  phase is written right after the step that completes it; "rows deleted" is
  written in the transaction that deletes the rows. The row goes when the
  deletion is done.

  | Phase | What is true | Startup | Restore | Retry | Rebuild | Export |
  |---|---|---|---|---|---|---|
  | planned | Some folders may be in `archive/.purge/<entry>`; nothing retired or deleted | undo | undo | undo, then start again | leaves the plan's folders out | undo first, or refuse |
  | moved | All folders moved aside and combine records copied there; some records may be retired | undo | undo | undo, then start again | leaves the plan's folders out | undo first, or refuse |
  | rows deleted | Point of no return: rows gone, folders still aside | finish | not possible | finish | leaves the plan's folders out | finish first, or refuse |
  | files removed | Moved folders and scratch gone; an entry that stays isn't saved yet | finish | not possible for a whole entry | finish | leaves the plan's folders out | finish first, or refuse |

  Undo moves folders back (last moved, first back), restores each combine
  record byte for byte, removes the deletion's `.purge` folder and forgets the
  row. A deletion the person was told failed, or that a restore cancelled, is
  never finished. Finish only goes forward. A step that fails again is logged
  and noted on the row and tried at the next start or request; startup never
  refuses to start because of one. Meanwhile a rebuild leaves every folder of
  a saved deletion out, and if one it left out can still be undone, it doesn't
  mark the catalog current, so the start after the undo rebuilds again. Plan
  files an older release saved in `state/item-purges/` are finished at
  startup, never undone: that release retired combine records first without
  keeping a copy, and promised to finish every saved plan. Startup moves the
  plan's folders aside, retires its records and deletes its rows, writing the
  row as "rows deleted" in that transaction, then removes the file. A plan
  that can't be finished yet, or can't be read, stays as a file and is
  logged; a rebuild leaves its folders out meanwhile. While one waits,
  restoring its entry is refused (the next start would otherwise delete the
  restored entry), and a new deletion of that entry finishes it first or
  refuses, so the two never share the entry's `.purge` folder. Startup
  leaves alone a plan whose entry also has a deletion saved as a row.
  Deleting a collection removes its old plan files with its rows. An export
  tries to finish such plans first and refuses, naming them, while any is
  left.

  A request whose step fails after the point of no return still succeeds,
  since the deletion happened: its answer says clean-up is still to do
  (`cleanup_pending`). A background worker settles every saved deletion the
  way a new request for that entry would, under the archive writer: a newly
  saved one within seconds, then, while it keeps failing, each one twice as
  long after the last try, up to ten minutes. A retry or the next start
  also finishes it. The plan
  records the collection and who asked. Once the entry's rows are gone those
  are what a retry is checked against: the person who asked may finish it,
  and so may anyone who can curate that collection now. Anyone else gets the
  same "not found" as for an entry that never existed.

  When the deletion is done, `private.pending_deletes` (`kind='purged_item'`) keeps each deleted
  entry's id, its collection, who asked and the plan, so the same check
  still applies to a retry after that, for example when the first answer
  was lost. Such a retry looks for anything the deletion left behind and
  removes it under the archive writer, then answers success: the entry's
  `.purge` folder, folders named by a deleted entry's id, import and upload
  scratch folders, and rows keyed by a deleted entry or by its originals,
  imports, jobs, covers and other attachments of the entry or its
  originals, and check results. Photos of its physical copies are not
  looked for. Something goes only
  when it provably belongs to them: it is named by a deleted entry's id
  (never used again), or its catalog row names a deleted entry or one of its
  originals. Some attachment, check result and job ids are worked out from
  their inputs, so anything another entry, an open import or a running job
  uses stays, and is logged; a kept import keeps its intent row. A folder
  stays, as a new deletion's plan refuses, while another entry's originals
  are stored in it or an attachment that stays keeps its bytes in it, and
  every entry folder stays while any attachment record of the collection
  can't be read. Leftover folders are moved into `.purge` before
  their rows are deleted, so a crash part way never leaves a folder a
  rebuild would read back. A deletion finished by an older release kept no
  plan, so a retry looks by the entry's id alone. If a step fails, the
  retry says the entry is deleted but some leftovers couldn't be removed
  yet, without the detail, which goes to the server log; asking again
  tries again. Once the collection's own deletion finishes, its entries'
  rows keep only their ids.

  Deleting chosen originals of an entry that stays works the same way:
  `private.pending_deletes` (`kind='purged_capture'`) keeps, for each deleted original, its entry,
  who asked and the plan. A retry naming only originals already gone from
  that entry looks for the same leftovers, except that the entry, and
  anything named by its id, stays; it answers success whatever revision of
  the entry the request names. The person who asked may retry it, and so
  may anyone who may delete files there now; someone allowed only because
  they asked is refused if any named original is back on the entry, so the
  store never starts a new deletion for them. Deleting the collection
  removes these rows.

  Both kinds of retry refuse on a read-only collection, whoever asks. Under
  the same writer hold that removes a `.purge` folder, a retry checks that
  no deletion of that entry is saved (a row or an older release's plan
  file): an entry that stays may have had one started since the retry
  last looked, and its folder holds live originals until it is undone. If
  one is saved, the retry removes nothing and asks to try again later.
- Deleting one attachment deletes its catalog row and saves its plan
  (`private.pending_deletes`, `kind='asset'`) in one transaction, then removes its files. A
  failure removing them answers success with `cleanup_pending`; asking
  again, the next start or an export finishes it, and an export refuses,
  naming it, while it can't. Some attachment ids are worked out from their
  inputs (a fetched cover's), so before anything is saved under an id, an
  unfinished deletion of that id is finished, or the save refuses.
  Deleting an attachment an entry deletion has moved aside, before that
  deletion's point of no return, is refused until it is settled.
- Deleting a whole collection drops its catalog rows and the private rows
  that make it visible or let work start, and saves a small plan in
  `private.pending_deletes` (`kind='collection_run'`), in one transaction checked against the caller's
  current role inside it. Background work then moves its folder into
  `archive/.purge/` under the writer and deletes it with no lock held, and
  removes its job history and stored answers a page at a time, retrying on
  failure; those jobs are hidden meanwhile. Rebuilds skip deleted collections' folders, startup repeats the
  first step for any saved plan before checking the catalog, and triggers on
  the write connection refuse new imports, jobs, grants and suggestions for a
  collection that no longer exists.
- Both kinds of permanent deletion mark the catalog checkpoint current again
  only if it was current before, so a rebuild a start needs is never skipped.
- Expected revisions reject stale edits.
- Archive identity is bound to the local state and remote-mount guards fail
  closed. Running two servers against one archive is not supported and is not
  detected across hosts — the operator must prevent it.
- Imports stage and verify payload bytes on the archive filesystem before taking
  the writer; a single publication worker then promotes them.
- An import's publication writes its files, then its integrity Evidence, then
  the entry revision that lists that Evidence, each as its own revision. A stop
  between any two leaves whole records, and the next start or a Retry finishes
  it: a rebuild keeps Evidence the entry doesn't list yet when every file set
  it names belongs to one of the entry's own Captures (every new entry
  revision lists all of the entry's Evidence), and otherwise leaves it out of
  the catalog but keeps it in the archive. A retry reuses a Capture, Evidence
  or entry revision already in the archive instead of writing that revision
  number again with new bytes.
- Every entry save, artwork save and metadata save, and every album grouping
  for the entries and metadata it rewrites, first brings its catalog rows up
  to a revision already in the archive. A save that failed after its
  revision folder was moved into place therefore doesn't block later saves
  until a restart: a caller holding the older revision gets an ordinary
  Conflict.
  When the entry's row moves forward this way, the rows of Capture revisions
  that the same save wrote for the entry (it writes one for a Capture that
  has no catalog row yet, as in entries from before Captures had their own
  rows) move forward too, read with the same reader a full rebuild uses. The
  normal save only compares the newest revision folder's name with the
  catalog.
- A file at a journal's published path is that publication's only once the
  journal records its bytes as staged and its staged copy has moved away.
  Before that, the file belongs to another publication, whatever bytes it
  holds: a revision number an earlier failed save already put in place, or
  an artwork picture that every revision of that artwork shares. Startup
  undoes a publication whose move never happened without checking or
  removing such a file. A save that finds its artwork picture, or an import
  publication that finds the import's files, already in place records in its
  journal that it reuses those files before dropping its own staged copy, so
  undoing it never removes them. It refuses until the next start while
  another unfinished save moved those files into place and could still be
  undone; a save whose revision is already in place counts as finished,
  since startup never undoes it. Undo also keeps any picture a saved revision of
  that artwork lists, reading only that artwork's revision records.
- Journals are format 2, which added that reuse record. Startup converts a
  format 1 journal before settling it and saves the conversion: in an
  artwork journal, every picture whose staged copy is gone while a file sits
  at its path counts as reused, since the earlier release already dropped
  staged copies of pictures it reused. An import publication's journal
  converts the same way for the import's files, which it also reused when it
  found them already in the capture's folder. Other kinds convert unchanged. A
  release that only knows format 1 refuses to start on a format 2 journal.
- Catalog reads use separate read-only WAL connections, so browsing stays
  responsive during imports.

### Commands

Mutations go through application commands that take an `Idempotency-Key`. The
receipt is bound to a digest of the validated typed request before any mutable
configuration is resolved: a retry with the same input returns the original
result, a changed input with the same key is rejected. Receipts commit together
with their effect (in the same SQLite transaction, or via a publication marker
recovered at startup). Authentication ceremonies, upload chunks and one-time
secret issuance use their own state machines instead. Details are in the
[API contract](../api/README.md).

## Background work

Durable Jobs run imports, integrity checks, catalog matching, metadata and
artwork lookups, fingerprinting and AccurateRip verification.

- Jobs freeze their inputs at admission. A `SourceFingerprint` covers the typed
  source, every file's length and SHA-256 in order, and parameters; changed
  inputs make old results historical.
- Publication is fenced by the Job claim, generation, source identity,
  authorization and cancellation; the Store checks the claim itself. A cancelled
  or superseded Job cannot publish.
- Shared child work records its requesters; cancelling the last owner cancels it.
  Batch jobs (bulk imports, metadata lookups, AccurateRip batches) fan out to
  per-item Jobs.
- Upstream results commit before downstream work advances. A periodic recovery
  loop resumes unfinished workflows after restart.
- Processing defaults to four workers; provider lookups are capped overall and to
  one active Job per provider. See [configuration](configuration.md).
- UI lifetimes never own Jobs: closing a panel aborts its reads, not server work.
- Missing optional tools or providers never block basic preservation.

## Evidence

Integrity hashes, structural checks, MusicBrainz identity, AccurateRip results
and game DAT matches are different claims and recorded separately. Evidence
records the exact source bytes, algorithm/version, coordinates and coverage.
Partial or ambiguous results never count as full verification, and MusicBrainz
identity never proves audio correctness. Repeated identical provider responses
are stored once; equivalent lookups do not need a permanent history.

## Reads and playback

- Library reads use revision-bound projections with independent counts,
  byte-bounded pages and tracks loaded on demand. Clients track their own refresh
  progress and caches; the server keeps no client refresh sessions.
- Browsing, searching, availability polling and job admission never read or hash
  full payloads, and never start providers or encoders.
- Playback streams requested bytes (with ranges and ETags) without verifying the
  whole file first. Read errors surface on the media request. Integrity checks are
  separate, explicit work.
- Playback and exports convert audio to FLAC or Opus on demand via FFmpeg into a
  size-limited persistent LRU cache (`[audio_cache]`, outside the archive) without
  touching the archive or creating Jobs. Streams start progressively while
  converting, deduplicate concurrent requests for the same track/format, prefetch
  upcoming tracks at lower priority, verify cached FLAC PCM against the source
  before promotion, and serve byte ranges on cache hits.
- FFmpeg can't record the length of FLAC it writes to a pipe, and browsers then
  drop the stream's final, shorter block. Progressive FLAC made from PCM (WAV and
  CD images) therefore gets its exact sample count written into the stream header.
  Progressive FLAC decoded from compressed files still has no length in its header.
- Media is exposed through authorized opaque readers, never archive paths.
- Artwork is shown beside game and music text in browsing, search and offline
  views. Missing artwork and uncertain identity are different states.

## Exposure and authentication

- There are three surfaces: client, curation and administration. Public curation
  and administration are off by default; enabling public administration also
  exposes curation. Disabled surfaces are not routed at all (pages, scripts and
  APIs).
- Whether a request is public or private comes from which listener it arrived
  on, never from source IP, DNS or forwarded headers. The server provides a
  public loopback origin, a private loopback origin, a LAN TLS listener, and an
  optional private TLS listener on a named interface.
- Exposure grants no collection role; roles (Viewer, Curator, Owner) are always
  enforced, and server administrators get no implicit collection access.
  Someone with no role in a collection gets "not found" for it and for its
  entries and batches, the same answer as for an id that doesn't exist, so
  they can't tell which ids exist. "Permission denied" is only for someone
  who can see the thing but lacks the role for the action, such as a viewer
  editing.
- Where administration is reachable, a server administrator may list one
  account's roles across every collection and change or remove them
  (`CollectionService::account_access` / `change_account_access`), without a
  role there. That shows grants, not entries. Several changes go through the
  same grant write and only-Owner rule as a collection's People settings, in
  one transaction with the command receipt: all are saved or none.
- Server administrators are trusted with every collection's access. Through
  that route they can raise (up to Owner), lower or remove any person's
  existing role in any collection, without holding a role there themselves.
  Giving someone a first role in a collection still goes through that
  collection's Owners.
- Both ways of changing someone's access are audited. A collection's People
  settings write through `AccessPort::set_grant`, and an account's Collection
  access through `AccessPort::set_account_grants`; both take who is making the
  change and share one audited step, which adds a security audit entry in the
  same transaction as the change and its command receipt. So both are saved
  or neither is, a refused change writes none, and a retried command replays
  its receipt without a second entry. An Owner's change through People is
  recorded as `collection_access_changed`; an administrator's change through
  Collection access as `collection_access_changed_by_administrator`. Both
  record who made it, whose access changed, the collection, and the old and
  new role (none for a new grant or a removal).
- Passwords use Argon2id; passkeys use standard WebAuthn on one configured HTTPS
  origin. Browser sessions are HttpOnly, Secure, SameSite cookies, and
  state-changing requests require an exact allowed Origin.
- Native clients enroll through a browser approval and then trust only the
  server's enrolled certificate. There is no "accept invalid certificate" option.
- Authentication throttling is in-process and resets on restart.

See [configuration](configuration.md) and [security](decisions/security.md).

## API

Route groups are annotated once and drive both Axum routing and the OpenAPI
document `api/openapi.v1.json`; `web/src/generated/api.ts` is generated from it.
Neither is hand-edited. After changing a route or DTO, run
`python3 scripts/api_contract.py --write`; CI runs it without `--write` to check
for drift. See the [API contract](../api/README.md).

## Web UI

The UI lives in `web/src` and is bundled into the server binary at build time, so
rebuild the server after changing web assets. Asynchronous UI work uses
`OperationScope`, which ties a request to the current target so a late response
cannot act on a view the user has left. Visual style is described in
[design](design.md).

### Bundles

`app.js` is served on every listener, including to viewers on the public
address. It holds the shell (router, sidebar, addresses), the Library, Lists,
the entry page for viewing, the Settings page layout and the player. Screens
only curators or administrators use ship as separate files (`curation.js`,
`administration.js`, `collection-access.js`, `library-*.js`,
`purchase-inbox.js`, `security.js`) that the server serves only where they
are allowed; the shell loads them on demand (`lazy-management.ts`, re-exported
from `@collector/runtime` so every bundle shares one module cache and retry
counter). The Remove or delete dialog, file deletion, purchase details and the AccurateRip
check load from `curation.js` this way; each entry tab's editing parts are in
`curation-<tab>.tsx`, and `curation.tsx` only mounts them. The shared track
list (`music-tracks.tsx`) is for listening and on-demand downloads. The track
list's "Edit tracks" form is a curation part (`TrackEditor` in
`curation-overview.tsx`); what it saves is worked out in `track-edits.ts`.

A lazy file imports shared code from `@collector/runtime`, which resolves to
`app.js`, so there is one React, one play queue, one upload list and one
collection type registry. `build-guard.mjs` fails a lazy build that imports
React, React DOM or one of the shared files directly, comparing resolved
paths so no spelling of the path slips through (`tests/build-guard-model.mjs`).

### Pages and addresses

The shell has five places: Library, Lists, Add (`/imports`), Review (`/review`)
and Settings (`/settings/<section>`). An entry has its own page,
`/entry/<id>/<tab>` with the tabs Overview, Identity, Copies, Files and
Attachments; anyone who cannot edit the entry (viewers, and everyone on the
browsing listener) sees Overview, a read-only Files tab (saved files to
download and recorded checks) and Attachments. An entry opened from Review
(`?from=review`) stays under Review in the sidebar. Activity (`/activity`)
belongs to Settings. Pages for curators tell anyone else why they
cannot be used and lead back to the Library.

The Library has no side pane. An album row (one the server reports album
playback for) expands in place to list its tracks, read only then from the
track summaries; nothing reads file contents while browsing. The address's
`item` names the expanded row, changed in place rather than as a new history
entry, so Back from an entry's page shows it still open. Play next and Add to
queue go through the one play queue (`music-queue.ts`).

`browse-location.ts` reads and builds addresses and `browse-navigation.ts`
moves between them; no other file does either. Reading an address ignores
trailing slashes and keeps malformed escapes as text (so they name nothing
instead of failing). Moving keeps each page's own search and filters to that
page, and records the page before each history entry so "‹ Library" and "‹ Settings" go
back instead of stacking copies. Activity also records the page it was opened from, and its way back returns
there, named by it (its Settings section when opened from an address). A plain click on a link to one
of the app's own pages moves through `navigate` rather than reloading the app.
Settings sections: leaving the list for a
section adds a history entry, moving between sections replaces it. Moving to
another page asks first when a form holds unsaved text (`data-unsaved="true"`)
or a page-owned upload runs (`data-uploading="true"`). Uploads started on Add
are listed in `uploads.ts` and keep running across pages, shown by the upload
bar; closing the tab or signing out asks while any run.

### Collection type registry

Each collection type (music, games, later video) supplies the same slots, and
shell files ask `collection-types.ts` instead of testing a type id. A type the
registry does not know gets a plain fallback, so new server modules still open.

What a type supplies (`CollectionTypeParts`):

- `key`: path-safe name; its Settings sections live at `/settings/<key>/<id>`.
- `nouns`: the entry and its parts, each with singular and plural (music: album;
  disc, track). Lists name an added part with these words.
- Library: `rowFacts`, `sorts` and `filters` (`{id, label}`), `searchFields`
  (what search matches besides the title; `searchPlaceholder()` words the
  search box from them) and `lists` (what a list holds for a whole entry or a
  part), `albumGroups` (whether several entries can be combined into one;
  only then do Library ticks offer Group as one album), and `creditViews`
  (whether a selected collection offers a Credits browse view for producers,
  composers, labels and other credited roles). The Library offers only the selected collection's sorts and filters
  and corrects others. Show filters are about what you own and what plays;
  what needs fixing is Review's. A row's status is not a type part: the server
  marks a row that Review lists under Needs you (`needs_you`, curators only),
  and a healthy row shows nothing.
- `trackList` (the heading over an entry's playable tracks), `partKinds` for
  physical copies, `identifiedBy`, `add` (whether Add asks for a folder layout)
  and `purchasesCreateEntries`. The Review reasons a type can
  have, and their words, come from the server (`/review/reasons`), not from here.
- `components`: `facts`, `HeaderActions` (such as Play) and `Overview`,
  attached by
  `type-overview-parts.tsx`; `FilesExtras`, by `type-files-parts.tsx`; and `settings` (sections under Settings → This
  collection, each with the role it `requires` and the Review ways out it
  `fixes`, which the entry page's problem strip opens it for), by `type-settings-parts.tsx`.

What the server can do for a type is not a registry part: the web reads it
from what the server sends. Identity shows an online search, covers from
another release, a System choice and catalog identification only as the
entry's review allows (`providers` that apply, `recognized_systems`,
`catalog_identification`; `identityTools()` in `identity-model.ts`), names a
match's source by its `provider_label`, offers the expert file checks the
entry's `presentation.capabilities` list (`file-checks.ts`), and words a FLAC
download as carrying album details only when the entry says
`album_downloads`.

Where type code may live: `collection-types.ts` (light data, safe for every
bundle) and the `type-*-parts.tsx` files (components, `app.js` only), plus the type's
own component files they import. A component that only curators need is
loaded from a curation-only bundle through `LazyManagement`, never imported
into `app.js`. Lazy files read the registry from `@collector/runtime`.

## Adding a module or subsystem

Before adding a collection type or subsystem, identify its data, invariants,
capabilities, persistence and UI contribution, and where each sits in the layer
table. If it would bypass an existing boundary, change the boundary first. Avoid
a second importer, authorization check, parser or playback queue in a frontend.

## Feature guides

- [Game identification and DAT catalogs](game-identification.md)
- [Digital purchases and album matching](digital-purchases.md)
- [Audio support](audio-preparation.md) and [game-disc audio](game-disc-audio.md)
- [Library reads](layered-library-refresh.md) and [player metadata](album-metadata-consumers.md)
- [Private playback](automatic-private-playback.md) and [direct HTTPS media](../deploy/container/media.md)
- [Email purchases](email-purchases.md) and [inbox cleanup](inbox-cleanup.md)
- [Archive export](archive-export.md) and [server operations](server-operations.md)
- [Product requirements](release-requirements.md)
