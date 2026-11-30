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
  workspace, pinned by Git revision in `Cargo.toml`; no sibling checkout is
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
interchangeable: work, edition, item, specimen (a physical copy), component,
carrier, capture, representation, package file, asset, evidence, processing
observation, snapshot and recipe. Paths and SQLite row IDs are never identity.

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
  they came from; the entry then gets a new revision. Works, editions, snapshots,
  list entries and analysis results another dump shares are kept, as are ids in
  a surviving entry's metadata lookup history and evidence owned by a merged
  placeholder. Originals and covers an older archive kept inside the entry's
  folder go with it, as do that entry's schema migration markers (startup
  checks each marker's entry exists, so they are removed first). An entry
  whose folder still holds another entry's files can only stay removed.
- A combine record names the exact files of every entry it combined, and is
  checked when the archive loads. Deleting any of those files retires the
  record: it keeps the surviving members, and its undo data is replaced by a
  note, so that combine can no longer be undone.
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
  works/<id>/revisions/<n>/...
  editions/<id>/revisions/<n>/...
  items/<title>--<id>/revisions/<n>/...
  captures/<id>/revisions/<n>/...
  captures/<id>/payload/<representation-id>/<original package paths>
  assets/<id>/payload/original.<ext>, thumbnail.png
  evidence/<id>/revisions/<n>/...
```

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
  row in `private.item_purge_runs` holding its plan and its phase. The row is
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

  When the deletion is done, `private.purged_items` keeps each deleted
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
  `private.purged_captures` keeps, for each deleted original, its entry,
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
  (`private.asset_purges`) in one transaction, then removes its files. A
  failure removing them answers success with `cleanup_pending`; asking
  again, the next start or an export finishes it, and an export refuses,
  naming it, while it can't. Some attachment ids are worked out from their
  inputs (a fetched cover's), so before anything is saved under an id, an
  unfinished deletion of that id is finished, or the save refuses.
  Deleting an attachment an entry deletion has moved aside, before that
  deletion's point of no return, is refused until it is settled.
- Deleting a whole collection drops its catalog rows and the private rows
  that make it visible or let work start, and saves a small plan in
  `private.collection_purges`, in one transaction checked against the caller's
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
artwork lookups, fingerprinting and audio preparation.

- Jobs freeze their inputs at admission. A `SourceFingerprint` covers the typed
  source, every file's length and SHA-256 in order, and parameters; changed
  inputs make old results historical.
- Publication is fenced by the Job claim, generation, source identity,
  authorization and cancellation; the Store checks the claim itself. A cancelled
  or superseded Job cannot publish.
- Shared child work records its requesters; cancelling the last owner cancels it.
  Batch jobs (album preparation, bulk imports) fan out to per-track Jobs.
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
- Live playback can transcode to FLAC or Opus per stream without touching the
  archive or creating Jobs. Saved preparations (FLAC/Opus derivatives) are
  explicit, recorded with their recipe, and lossless output is checked against
  the source PCM.
- FFmpeg can't record the length of FLAC it writes to a pipe, and browsers then
  drop the stream's final, shorter block. Live FLAC made from PCM (WAV and CD
  images) therefore gets its exact sample count written into the stream header.
  Live FLAC decoded from compressed files still has no length in its header.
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
are allowed; the shell loads them on demand (`lazy-management.tsx`). The
Remove or delete dialog, file deletion, purchase details and the AccurateRip
check load from `curation.js` this way; each entry tab's editing parts are in
`curation-<tab>.tsx`, and `curation.tsx` only mounts them. The shared track
list (`music-tracks.tsx`) is for listening only; extra formats are made and
removed on the Files tab (`extra-formats.tsx`, in `curation.js`). The track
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
(`?from=review`) stays under Review in the sidebar. Activity (`/activity`) and
Extra formats belong to Settings. Pages for curators tell anyone else why they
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
back instead of stacking copies. Activity and Extra formats also record the page
they were opened from, and their way back returns there, named by it (their
Settings section when opened from an address). A plain click on a link to one
of the app's own pages moves through `navigate` rather than reloading the app.
Settings sections: leaving the list for a
section adds a history entry, moving between sections replaces it. Moving to
another page asks first when a form holds unsaved text (`data-unsaved="true"`)
or a page-owned upload runs (`data-uploading="true"`). Uploads started on Add
are listed in `uploads.ts` and keep running across pages, shown by the upload
bar; closing the tab or signing out asks while any run.

### File ownership

Each chunk of the UX rework owns the files in its row and edits only those,
plus the smallest edits elsewhere (listed in its report). Every file under
`web/src` (except the generated `generated/api.ts`) is in exactly one row;
`scripts/check_architecture.py` fails when one is missing or listed twice,
and when `SHELL_FILES` differs from the Shell row. Files in the Shared row
take additive edits only (a new type entry, a new export, a new style rule).

Some work needs a file another chunk owns. Those chunks edit it one after
another, in the order given, never at the same time; the coordinator runs
them in that order. `check_architecture.py` checks that each file and chunk
named here exists.

Sequenced edits:

- `app.tsx`: L1 → L4 → R3
- `entry-page.tsx`: E6 → R2 → R3
- `library-page.tsx`: L1 → L2 → L3 → L4
- `library-imports.tsx`: A1 → A2 → A3 → A4
- `library-metadata.tsx`: R1 → R2
- `library-rows.tsx`: L1 → L2 → L3
- `asset-upload.tsx`: E5 → E2
- `purchase-fields.tsx`: E3 → A2
- `purchase-inbox.tsx`: S2 → A3
- `administration.tsx`: S1 → S2 → S4

What each does there: L1 removes the side pane (`library-page.tsx`, and the
`viewing-entry` class in `app.tsx`); L4 folds the Library heading, search and
Add into one row (`app.tsx` draws them today); R3 adds queue mode (the
queue in the entry address through `browse-navigation.ts`, and its steps and
return to Review in `app.tsx`); E6, then R2, make the problem strip's buttons act
(the strip, now `problem-strip.tsx`); A2 to A4 change their own state and
handlers in the `useImportsPage` hook; R2 moves the row actions out of `library-metadata.tsx`;
S1 and S2 move Collections and Game catalogs out of `administration.tsx`.

One exception to "additive only": L2 may remove the Library filter entries
and the status heading it replaces from `collection-types.ts`.

| Chunk | Files | Notes |
| --- | --- | --- |
| Shell | `app.tsx`, `sidebar.tsx`, `browse-navigation.ts`, `browse-location.ts`, `browse-scroll-restore.ts`, `work-navigation.ts`, `running-work.tsx`, `sign-in.tsx`, `lazy-management.tsx`, `album-playback.ts`, `entry-page.tsx`, `entry-tab.ts`, `entry-parts.tsx`, `settings-page.tsx`, `settings-sections.tsx`, `action-menu.tsx`, `more-button.tsx`, `info-help.tsx`, `dialog.ts`, `authentication-coordinator.ts`, `operation-scope.ts`, `use-operation-scope.ts`, `work-progress.tsx`, `collection-chooser.tsx`, `selected-collection-model.ts`, `grant-command.ts` | Type-neutral plumbing; these files never name a type id. |
| Shared | `runtime.ts`, `collection-types.ts`, `uploads.ts`, `presentation-labels.ts`, `import-step.ts`, `audio-profiles.tsx`, `preparation-presets.ts`, `read-alerts.ts`, `roles.ts`, `app.css`, `imports.css`, `metadata-review.css`, `dialog.css` | Additive edits only. `read-alerts.ts` keeps each background read's alert until that read next succeeds (Review, Activity, Add). `roles.ts` is the one list of collection roles and what each allows, for People and Accounts. `import-step.ts` names the step an import is on for Review rows, Activity and the import panel, from the phase, source and tasks the server reports. |
| E1 Overview | `entry-overview.tsx`, `curation-overview.tsx`, `type-overview-parts.tsx`, `music-tracks.tsx`, `music-tracks.css`, `track-edits.ts` | Also the header (Play, facts, problem strip parts) and L4's "game header like albums". |
| E2 Identity | `entry-identity.tsx`, `identity-parts.tsx`, `curation-identity.tsx`, `metadata-review.tsx`, `metadata-candidates.ts`, `identity-model.ts`, `identity-compare.tsx`, `identity-cover.tsx`, `details-form.tsx`, `digital-album-matching.tsx`, `musicbrainz-disc-submission.tsx` | |
| E3 Copies | `entry-copies.tsx`, `curation-copies.tsx`, `inventory-editor.tsx`, `copies-model.ts`, `purchase-details.tsx`, `purchase-fields.tsx` | |
| E4 Files | `entry-files.tsx`, `entry-stored-files.tsx`, `curation-files.tsx`, `entry-file-parts.tsx`, `type-files-parts.tsx`, `extra-formats.tsx`, `extra-formats-model.ts`, `processing-workspace.tsx`, `file-checks.ts`, `check-results.ts`, `import-workspace.tsx`, `clean-reimport.tsx`, `accuraterip-check.tsx`, `saved-formats.tsx`, `library-preparation.tsx` | `import-workspace.tsx` is used only by Activity (an import left without an entry). `entry-stored-files.tsx` is the read-only Files tab for readers who cannot edit; it is in the main bundle. `entry-file-parts.tsx` holds what both Files tabs show (recorded checks, Add file to queue). |
| E5 Attachments | `entry-attachments.tsx`, `curation-attachments.tsx`, `asset-editor.tsx`, `asset-upload.tsx`, `document-attachments.tsx`, `attachments-model.ts`, `assets.css` | |
| E6 Clean-up | `curation.tsx`, `curation-part.ts`, `remove-entry.tsx`, `entry-removal.ts`, `deletion-notice.ts`, `entry-problems.ts` | `entry-problems.ts` decides what each problem strip button does. `deletion-notice.ts` words what a permanent deletion did, for the shell and the entry page alike. |
| S1 Collections | `settings-collections.tsx`, `settings-collections-page.tsx` | The page loads from `curation.js`. |
| S2 This collection | `settings-collection.tsx`, `type-settings-parts.tsx`, `collection-access.tsx`, `collection-general.tsx`, `collection-rename.ts`, `collection-storage.tsx`, `people-changes.ts`, `game-catalogs.tsx`, `library-settings.tsx`, `purchase-inbox.tsx`, `mail-connection.tsx` | The forms load from `collection-access.js`; Game catalogs from `administration.js`, Import defaults from `curation.js`. `collection-rename.ts` is the rename request both General and Server → Collections send. Who is a collection's only Owner comes from the server (`only_owner` on each person). |
| S3 You | `settings-you.tsx`, `security.tsx`, `passkeys.ts`, `pair-device.tsx`, `remote-media-test.tsx`, `appearance.ts`, `playback-preference.ts` | |
| S4 Server | `settings-server.tsx`, `administration.tsx`, `server-settings.tsx`, `server-accounts.tsx`, `account-actions.ts`, `account-access.ts` | The sections load from `administration.js`; `administration.tsx` is only that bundle's list of exports. |
| A1 Check step | `library-imports.tsx`, `add-check-step.tsx`, `add-model.tsx`, `import-file-tree.tsx`, `import-file-order.ts`, `intake-plan.ts`, `ingest-status.tsx` | `library-imports.tsx` holds the page's state and composes the A parts. |
| A2 Grouping | `add-grouping.tsx`, `add-grouping-model.ts`, `import-album-editor.tsx` | |
| A3 Sources | `add-sources.tsx`, `add-sources-model.ts`, `inbox-package-chooser.tsx`, `package-upload.ts`, `destination-chooser.tsx`, `manual-entry.tsx`, `intake-drafts.ts` | Email receipts (`purchase-inbox.tsx`) is a source on Add and still loads from `purchase-inbox.js`. |
| A4 After import | `add-after-import.tsx`, `add-after-import-model.ts`, `add-upload.ts`, `upload-bar.tsx` | The finished summary, inbox cleanup offer and the receipt recorded on the new entry. |
| R1 Lists | `library-metadata.tsx`, `review-list.ts`, `review-reasons.ts`, `bulk-library-review.tsx` | |
| R2 Row actions | `album-grouping.tsx`, `guided-ingest.tsx`, `review-row-fixes.tsx`, `problem-actions.ts`, `problem-strip.tsx`, `review-entry-panel.tsx` | `review-entry-panel.tsx` is Review's fix panel for one entry: the problem strip, the Identity parts (`identity-parts.tsx`, shared with the entry page's Identity tab) and the import history. `problem-strip.tsx` is the problem strip, shown on the entry page and in Review's fix panel. `problem-actions.ts` sends the one-step fixes (accept, retry, check again, discard) for the problem strip and Review rows; `entry-problems.ts` decides which way out is which (and, with `panelFix`, which ones Review's panel does itself and which open the entry page), so they never disagree. `album-grouping.tsx` also holds the Identity tab's album grouping (`EntryGrouping`), for types with `albumGroups`. |
| R3 Queue mode | `review-queue-bar.tsx`, `review-queue.ts` | Queue mode walks Review's Needs you list on the entry page. The queue lives in the entry address (`queue=`, read by `browse-navigation.ts`): the list, its filters, the step number and the server's page cursor for the rows before the entry. Review list cursors resume after their sort key and are not tied to the library revision, so a change between steps does not end them. A step reads one or two rows after that cursor, and the total comes from `/review/counts`, so the list is never loaded to count it. When another entry stands at the step, a read narrowed to the current entry (`item_id`) says whether it left the list or only moved; a moved entry is remembered in the queue so it does not come round again. Review, its counts and the queue build their requests with the same `review-list.ts` functions. |
| L1 Album rows | `library-rows.tsx` | |
| L2 Row status and filters | `library-filters.tsx` (L4 added search and Add to it) | A row's one Needs you mark is in `library-rows.tsx`. |
| L3 Multi-select | `library-selection.tsx`, `library-selection-model.ts`, `collection-list-chooser.tsx` | Ticks on Library rows for curators. Each action reuses the single-entry path: the list dialog (`append_entries` adds every ticked entry in one change), the grouping screen from `album-grouping.tsx` (loaded from `curation.js`), and the remove request (`RemoveEntriesDialog` in `remove-entry.tsx`, hide only). A new collection, search or filter clears the ticks; a new sort keeps them, including ticked rows the new order hasn't loaded yet. |
| L4 Page shell | `library-page.tsx`, `import-origin.ts` | `import-origin.ts` names an import by its date and source (server folder or upload) wherever the Library or the entry page names one. The Library's one row of controls (search, Sort and show, Add) is in `library-filters.tsx`. |
| Lists (no chunk) | `collection-lists.tsx` | |
| Player (no chunk) | `music-player.tsx`, `media-dock.tsx`, `music-queue.ts`, `local-playback.ts`, `music-media-session.ts`, `playback-sw.ts`, `playback-format.tsx`, `digital-submissions.ts` | |
| Activity (no chunk) | `activity-page.tsx`, `library-activity.tsx`, `work-history.tsx`, `jobs.css` | |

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
  part), and `albumGroups` (whether several entries can be combined into one;
  only then do Library ticks offer Group as one album). The Library offers only the selected collection's sorts and filters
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
