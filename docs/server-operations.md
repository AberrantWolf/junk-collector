# Server operations

[← README](../README.md) · [Docker installation](../deploy/container/README.md) · [Configuration](configuration.md)

For Docker, start with the [container guide](../deploy/container/README.md); the
commands below work in either installation.

## Commands

Commands read `collector.toml` by default; put `--config FILE` before the command to
use another. "Stopped" means the server must not be running.

| Command | Purpose |
|---|---|
| `setup [--username NAME]` | Create storage, TLS identity, the first account and local browser config. Stopped. |
| `serve` | Run listeners and workers. Stop with Ctrl-C or SIGTERM. |
| `doctor` | Check configuration and encoders. Safe while serving. |
| `paths` | Show configuration, state, archive and certificate locations. Safe while serving. |
| `reindex` | Rebuild the catalog from the archive. Stopped. |
| `backup --destination PATH` | Write a verified full backup to a new directory. Stopped. |
| `validate-backup --backup PATH` | Check a backup's files and digests. |
| `restore --backup PATH --archive PATH --state PATH [--archive-only]` | Restore into empty directories; `--config` names the new config file. |
| `export-archive --destination PATH` | Export collections and originals without accounts or config. Stopped. |
| `validate-archive-export --export PATH` | Check an export's files and digests. |
| `import-archive --export PATH --archive PATH` | Import an export into an empty archive. See [archive export](archive-export.md). |
| `accounts [--limit 50] [--cursor NAME] [--state PATH]` | List accounts. Stopped. |
| `recover-account --username NAME [--state PATH]` | Reset a password (read from stdin). Stopped. |
| `unowned-collections [--limit 50] [--cursor ID]` | List collections with no Owner. Stopped. |
| `recover-collection-owner --collection-id ID --username NAME` | Give an ownerless collection its first Owner. Stopped. |
| `pairing` | Print server identity, public certificate and endpoints as JSON for native clients. |
| `enroll-archive` | Bind an existing archive to this state directory. Stopped. See [NFS archive](configuration.md#nfs-archive). |
| `inspect-collection-type --collection-id ID` | Show whether a legacy collection can be given a type. |
| `assign-collection-type --collection-id ID --expected-revision N --module MODULE` | Assign it. Unknown data is kept. Stopped. |
| `inspect-snapshot-duplicates` / `apply-snapshot-duplicates --plan PATH --backup PATH` | [Deduplicate provider snapshots](snapshot-duplicate-conversion.md). Stopped. |

## Before relying on an installation

- Choose permanent absolute paths for archive, state and config, and run the server as an
  ordinary user. Keep state on local disk; the archive may be on a NAS.
- Set the HTTPS origin and exposure before `setup`. `setup` never overwrites existing
  accounts, TLS or configuration.
- Import one package, download its originals and compare digests with the source; play
  a track and seek; restart and sign in again.
- Make a full backup and test restoring it into separate empty directories.

## Account recovery

With the server stopped, `accounts` lists usernames and `recover-account --username NAME`
reads a new password from stdin. Recovery signs out all browsers and apps and removes
pending approvals, recovery codes and passkeys; roles and admin status are kept. If the
config is damaged, pass `--state PATH` (the directory containing `private.sqlite`).

## Renaming and deleting a collection

A collection's Owner can rename or delete it. A server administrator can too,
even without a role in it, but only through a listener where administration is
reachable.

Both are in **Settings → Server → Collections**, which lists every collection you
have a role in (every collection, for an administrator there) with its type,
entry count and your role. Owners who are not administrators see that one
section of the Server group. **Delete…** opens a confirmation that names the
collection, lists what goes, says it can't be undone, lists unfinished work with
a way to cancel each piece, and enables **Delete permanently** only once the
collection's name is typed exactly. Collections whose files are still being
removed are listed under **Being deleted** until that is done.

Renaming changes the name people see. The collection keeps its id, entries,
lists, access and files. Its folder in the archive keeps the name it was created
with; ids, not folder names, identify everything, and the new name is stored
beside the creation record so `reindex`, backups and exports keep it.

Deleting is permanent. The request must repeat the collection's current name and
the entry count that was shown, so a stale or mistaken request deletes nothing,
and the account must have signed in within the last few minutes. Deletion is
refused while the collection has unfinished work: imports not yet added or
cancelled (including ones waiting for a decision in Review), imports of several
folders, tasks covering several entries, or other tasks in progress. Work with
parts is shown once with how much is left: an import of several folders with its
folders, a task covering several entries with its entries, and a task that works
through several tracks with its steps.

The delete confirmation lists each piece of work with who started it, and an
Owner (or an administrator, as above) can cancel any of them there, whoever
started it. Cancelling a task that covers several entries stops it in every
collection it covers, which the confirmation says. Some can't be cancelled from
there: a task that also covers collections you don't manage (only the person who
started it can cancel it), a
check that another import or request is also waiting for (it finishes on its own,
or stops once that other work is cancelled), and an import already being added
(it finishes on its own).

Cancelling an import stops it and keeps what it had received until it is
discarded. For an import from a server folder, the original folder stays where
it is. For an import uploaded from a browser, the copy held on the server is the
only one, which the confirmation says; deleting the collection afterwards removes
it.

Deletion removes every entry (removed ones too) with its originals, extra
formats, artwork, attachments, check results and metadata records; the
collection's lists, game catalogs, settings and access grants; its imports with
their history, staged files and scratch files; stored answers to earlier
requests that name it or its entries; and its email-receipt suggestions and the
email connection that delivered them (the mail profile stays and can be
connected to another collection). Folders in a server folder that its imports
came from are not touched, and are no longer offered for cleanup; remove them by
hand if you want. Other collections are not touched. The security log records
who deleted which collection, and the deleted ids are never reused. Asking again
for a deletion that already happened gets the same answer.

The collection disappears as soon as its records are deleted, in one
transaction that also saves a plan for its folder. The folder is then moved into
`archive/.purge/` and deleted in the background, a file at a time; the space it
frees is not reported. Its job history is removed in the same background step,
a page at a time, so a long history doesn't hold up the deletion or other
work; until then those jobs are hidden from Activity. Until that is done, the
collection is listed as being removed to its former Owners (and to
administrators where administration is reachable). If removing it fails, the
list says what is wrong and what to do in plain words, when the problem began
and when it was last tried; administrators also see the error itself. A failure is logged when it starts or changes, and
again once after a restart. Each collection is retried on its own, waiting longer
each time up to five minutes, so a newly deleted collection is not held up by
another one that keeps failing. Stored answers to earlier requests that name the
collection or its entries are removed in this step too.
Meanwhile the collection stays gone and `reindex` skips its folder. If the
server stops part way, the next start repeats the first step before it checks
the catalog, and still starts if the folder can't be moved yet.

`export-archive` removes such folders first, because an export carries no
record of the deletion and would bring the collection back; it never copies
`archive/.purge/`. If one can't be removed, or a deletion's record of what to
remove can't be read, the export stops and names the collection and where its
files are:
its folder under `archive/collections/`, or `archive/.purge/collection-<id>` once
moved aside. Fix what stops the removal (often permissions, or a full or
unavailable disk) and run the export again, or remove that folder by hand with
the server stopped. Make a [full backup](#full-backup) first if you might
want the collection back. The export also settles any permanent deletion of an
entry that stopped part way, undoing one that hadn't deleted anything yet, and
stops if one can't be settled yet.

## Full backup

A full backup contains the whole archive, the whole state directory (databases, TLS
keys, accounts, sessions, pending uploads and jobs) and the configuration. It includes
media. It does not include inboxes, external DAT files or encoder binaries; back those
up separately. Never copy live SQLite files by hand.

Stop the server, wait for it to exit, then:

```sh
collector-server --config /absolute/path/collector.toml backup --destination /backup/new-collector-backup
collector-server validate-backup --backup /backup/new-collector-backup
```

- The destination must not exist; its parent must exist outside both storage roots.
- The backup holds both server locks, settles pending publications and checkpoints
  SQLite first. A running server or unresolved journal makes it refuse.
- `inventory.v1.json` lists every file with its SHA-256; `complete.sha256` seals it and
  is written last. A backup without it is incomplete: retry to a new destination and
  never create the marker by hand.
- Files are `0600` and directories `0700`. Protect the backup like live state: it
  contains password hashes, sessions and the TLS private key.

In the container, backups go to fresh directories under `/data/backups`; see the
[container guide](../deploy/container/README.md).

## Restore

Keep the original server stopped. A full restore brings back the same server identity,
accounts, sessions, pending jobs and TLS key, so **retire the original before starting
the restored copy and never run both**, even on different ports. Restore refuses a live
original on the same host but cannot see one on another host.

Choose two absent or empty directories and a new config path whose parents exist. To
restore over the original paths, move the old directories and config aside first.

```sh
collector-server --config /restore/collector.toml restore --backup /backup/new-collector-backup --archive /restore/archive --state /restore/state
collector-server --config /restore/collector.toml doctor
collector-server --config /restore/collector.toml serve
```

Restore validates the whole backup, copies and rechecks each file, and writes the new
config last with only `archive` and `state` changed. It reports inbox, DAT and encoder
paths that it did not relocate; fix them for the new host, along with listeners, TLS
names, origins and endpoints. Pending work that refers to an old inbox needs that path
restored or the import retried.

An interrupted restore leaves `.restore-in-progress` in both directories and the server
refuses to start on them. Retry into fresh empty directories; do not delete the marker.

### Archive-only restore

For an independent copy, or to recover collections without the private state:

```sh
collector-server --config /independent/collector.toml restore --backup /backup/new-collector-backup --archive /independent/archive --state /independent/state --archive-only
collector-server --config /independent/collector.toml setup --username owner
collector-server --config /independent/collector.toml unowned-collections
collector-server --config /independent/collector.toml recover-collection-owner --collection-id COLLECTION_ID --username owner
```

This copies archive history only; `setup` creates a new server identity, account and
certificate. Assign an Owner to each collection you want, then share access through the
normal collection controls (an administrator does not get collection access
automatically). `recover-collection-owner` refuses collections that already have an
Owner, including a disabled one. Re-pair native clients afterwards.

To move collections to a fresh installation without accounts, use
[archive export/import](archive-export.md) instead.
