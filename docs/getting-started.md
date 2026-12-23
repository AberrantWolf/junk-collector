# Getting started

[← README](../README.md) · [Docker installation](../deploy/container/README.md) · [Configuration](configuration.md)

## Build from source

You need:

- the Rust toolchain pinned in `rust-toolchain.toml`, a C/C++ toolchain, CMake and
  pkg-config (plus OpenSSL headers on Linux);
- Node.js 24+ (to build the embedded web UI into `web/dist/`, which is not committed);
- network access on the first build, to fetch Cargo and npm dependencies including the
  `junk-libs` Git revision pinned in `Cargo.toml`;
- optionally `flac` (FLAC extra formats), `opusenc` (Opus extra formats) and `ffmpeg`
  (live playback conversion).

```sh
npm --prefix web ci && npm --prefix web run build
cargo build --locked --release -p collector-server
./target/release/collector-server setup
./target/release/collector-server doctor
./target/release/collector-server serve
```

Use a release build for real use; hashing and audio processing are slow in debug builds.

`setup` asks for a password (at least 12 characters) and creates:

- `collector.toml`, the server configuration;
- `.collector/archive`, the saved files and collection records;
- `.collector/state`, databases, accounts, TLS identity, jobs and temporary work;
- the first administrator account, `owner` unless you pass `--username NAME`.

The password can also be piped on standard input. Never pass it as an argument.

Open **http://localhost:9842** on the server and sign in. Use `localhost` exactly;
`127.0.0.1` is a different browser origin. For other computers, use browser-trusted
HTTPS (see [configuration](configuration.md#access-from-another-computer)).

To use permanent storage paths or custom certificate names, write `collector.toml`
**before** running `setup`, and pass it before the command:

```sh
./target/release/collector-server --config /absolute/path/collector.toml setup
./target/release/collector-server --config /absolute/path/collector.toml serve
```

Run the server as an ordinary user with access to its storage and server folders. Only one
server process may write an archive. Startup reuses an unchanged catalog and rebuilds
a missing or damaged one from the archive.

## Add your first collection

1. Sign in on a management address and choose **Create collection** (games or music).
   It opens **Settings → Server → Collections**, where collections are also renamed and deleted.
2. Open **Add** from the sidebar, select the collection, and choose where to add from:
   **This computer** (drop folders or files on the drop area, or use **Choose folders** /
   **Choose files**), **Server folder** (tick folders, then **Check folders**),
   **Email receipts**, or **No files, just record it**.
3. **Check** starts with a summary of the folders found. Folders that need a
   decision come first and are open; folders with something worth knowing (for
   example, no audio) come next; ready folders follow, one line each. A row's
   **⋯** menu shows its details (files, album playback, copy label), adds it to
   an existing entry, or skips it. The number of folders never changes this.
4. Choose **Start import**. It stays at the bottom of the window with the import
   options. The page then follows that import. Browser uploads need the browser
   tab open until they finish (a bar at the top of every page shows how far they
   have got; a stopped upload carries on when you choose the same files again).
   When nothing is left running, the page says what the import came to, for
   example "Import finished: 6 added, 1 needs you", with a link to each group in
   Review. Folders that asked for FLAC but could not get a copy are named there;
   they were imported with their original files only.
   For a server folder import, it also offers once to remove the imported
   folders from the server folder. Only folders whose import finished and whose
   originals are saved are offered; each file is compared with its saved
   original first, and a file that differs is kept. Folders left behind can be
   removed later in **Settings → Storage**; an import's own page says how its
   removal went.
5. Use **Review** to see what is still running, what was added and what needs you.
   A row's buttons fix its first reason in one step, the same way the entry
   page's strip does, such as **Accept as is**, **Retry**, **Discard** (asked
   first), **Add a cover** (opens the file picker) or **Delete** (opens the
   remove or delete choice). A row with no such fix has no button. Choosing an
   entry row opens its fix panel beside the list (in place of it on a phone):
   the same strip of reasons as the entry page, the name, match, search and
   cover, album grouping, and the import history with each import's details.
   Buttons for fixes that live only on the entry page (editing tracks, extra
   formats, an import's files) say "opens the entry page" and open it at that
   place. **Back to the list** returns to the list as you left it. Each row's
   **Open the entry page** link, and the panel's button of the same name, open
   the entry page where the first reason is fixed; **‹ Review** there comes
   back. A row for an import that never became an entry opens beside the list.
   **Work through these one at a time** opens the first entry of the list, with
   the same filters, on its entry page. A bar there says where you are ("3 of
   12 in Needs you") and has **Previous**, **Done, next** and **Leave queue**.
   **Done, next** only moves on; an entry you fixed leaves the list by itself,
   and the next one takes its place. An entry that only moved in the list (a
   new name, or a reason fixed while others remain) is not shown again. The
   queue is kept in the address, so a reload or Back keeps it; opening another
   page leaves it.

| Option | Use |
| --- | --- |
| Folders | A dropped or chosen folder can hold one entry or many. Set **Folder layout** when the guess is wrong. In a server folder, tick folders and choose **Check folders**. |
| Loose files | Dropped loose files, or **Choose files**, make one entry. Unassigned files are listed separately. |
| Analysis anchor | Pick the intended CUE or Redumper file when there are several. |
| Digital album playback | Choose tracks or a format, set the disc count and assign tracks to discs. All originals are kept. |
| Grouping | Folders named like `Album (Disc 1)` and `Album (Disc 2)` are suggested as one album; choose **Group** or **Keep separate**. To group other folders, tick their rows and choose **Group as one album**. A group shows as one row; **Ungroup** puts each folder back where it was going. Discs are numbered from their tags, then their folder names, then the order shown. |
| Copy label | For a folder that is grouped or added to an existing entry and is not a download. The same label within an album means one copy; different labels mean separate copies. Downloads are "Digital purchase". |
| Skip | Leaves a folder out of this import: nothing of it is uploaded or imported, and its files stay where they are. **Bring back** returns it until the import starts. A skipped folder leaves its group. |
| Add purchase details to all | One store, date, URL, order reference and price for every download in the check. Change one album's details later on its Copies tab. |
| Look up metadata | Find each entry's metadata and cover online after the import. |
| Also save as | An extra format made after the import: the collection default, nothing extra, FLAC (supported CDs and WAV) or Opus. FLAC/MP3 purchases play directly. |
| Save originals only | Keep the files without analysis, lookups or extra formats. |
| Interrupted upload | Reopen the unfinished import and choose or drop the same folder or files to resume. |
| No files, just record it | A source on **Add** that records an entry without files. Adding files later goes through **Add** too, so every import takes the same path. |
| Email receipts | A source on **Add** listing receipts found in your mail ([email receipts](email-purchases.md)). **Record purchase** saves it on an entry, then offers **Add files to it**. **Add its files** goes to the files first and fills in a download's purchase details. |

Keep disc image folders complete: BIN/CUE sets need their BIN files, and Redumper CDs need
the TOC, SCRAM, STATE and SUBCODE files. Files are preserved even when identification
or verification is unavailable. One import can hold up to 10,000 folders / 100,000
files; split larger folders between albums. Synology/macOS housekeeping files
are skipped; other hidden files are kept.

### Ripping a CD or DVD

With redumper installed:

```sh
cargo build --release --locked -p collector-cd-identity   # once, for automatic CD naming
./scripts/rip-cd.sh /path/to/dumps disk7 --auto
./scripts/rip-cd.sh /path/to/dumps disk7 "Album - Disc 1"  # fixed folder name, no lookup
```

The folder name (or `--auto`) comes last, so for the next disc you can recall the
command and change only the name. The middle argument is the drive (`diskN` on macOS,
`/dev/sgN` on Linux); omit it to use the first drive. Linux media must be unmounted. `RETRIES` (default 100), `SPEED`, `NO_COLOR`/`FORCE_COLOR` and
`REDUMPER=/path/to/redumper` are honoured. See `./scripts/rip-cd.sh --help`.

The helper detects CD and DVD media automatically from redumper's drive profile:

- **CD:** runs `dump` and `dump::extra`, keeping `disc.scram`, `disc.state`, `disc.subcode`, `disc.toc`, `disc.log` and all extra sidecars. With `--auto`, it spends up to 15 seconds on a MusicBrainz lookup and renames the generated `cd-<timestamp>-<suffix>` folder (for example `SQEX-11226`, with ` - Disc N` for multi-disc releases) only when exactly one release matches. Naming needs Python 3 and `collector-cd-identity` on PATH or in `target/release` (override with `COLLECTOR_CD_IDENTITY`).
- **DVD:** runs `dump` and `dvdkey` (for CSS key extraction/recovery), keeping `disc.iso`, `disc.log` and all redumper sidecars for Video collections. With `--auto`, it uses a `dvd-<timestamp>-<suffix>` folder and skips CD MusicBrainz lookup.

The helper never refines: if the dump reports SCSI/C2 (CD) or SCSI/EDC (DVD) errors, it finishes with a warning banner and a `redumper refine` command you can run by hand after cleaning or inspecting the disc. After a successful capture the disc is ejected and a summary banner reports the result.

Check `disc.log` for errors. For CDs, import the folder with `disc.toc` as the analysis anchor; Q-subchannel errors alone are acceptable for ordinary music CDs, and you can run **Check audio with AccurateRip** to check the audio itself. For DVDs, import the folder (`disc.iso` and sidecars) into a Video collection.

## Find your way around

The sidebar has five places: **Library**, **Lists**, **Add**, **Review** and
**Settings**. In the Library an album's row has **Play album**, **Add album to
queue** and **Open**; choose the row itself to show its tracks in place, each
with play, **Play next** and **Add to queue**. Other rows, such as games, open
their page when chosen. A row shows no status while all is well; when Review
lists the entry under **Needs you**, the row carries one small mark naming
what is wrong, which opens the entry. **Show** narrows the list by what you
own and what plays; finding what needs fixing is Review's job. On a phone,
search, **Sort & show** (which opens **Sort by** and **Show**) and **Add**
share one row. Curators can
tick rows to act on several entries at once: **Add to list**, **Group as one
album** (for types whose entries combine, such as music) and **Remove**, which
hides them; **Undo** or **Removed entries** brings them back. Deleting for good
is only on each entry's page. A new collection, search or filter clears the
ticks. Each entry has its own page (choose **Open** on it) with the tabs
**Overview**, **Identity**, **Copies**, **Files** and **Attachments**; viewers see
Overview, Files (the saved files to download, and the recorded checks) and
Attachments. **Identity** shows the name in use and where it came
from (typing a new one makes it yours; **Use the match's name** puts it back),
the chosen match set beside your own files (track counts, track lengths and the
disc ID), other matches, a MusicBrainz search, the cover and, for an album
another entry may belong with, album grouping: **Check the grouping** combines
them (keeping every copy), **These are separate** stops the suggestion, and a
disc can be moved back out into its own entry from the album's **Files** tab
(**Move to new entry…**). An uploaded cover
is used at once; a cover you no longer want can be deleted for good, except the
one you chose, until you choose another. **Copies** records the physical copies you own (with
their parts, such as discs, case and booklet), who has one on loan (a loan's
name and dates can be corrected later), copies you sold, gave away or lost
(kept under **Past copies**, where **Undo** brings one back as it was), and
purchase details: a copy's own, and under **Bought as files** those of imported
downloads. **Delete this copy** removes a copy's record for good, with its parts,
loans and purchase details, after naming all of it; it is refused while the copy
is lent or while imported files or attachments belong to it, and never touches
those or the other copies. **Files** lists each import,
named by when and where its files came from ("Imported 3 Mar 2026 from
server folder “music”", "by upload", or "Imported again … from the saved
originals" after **Run this import again**), with its original files (each downloadable, and an audio file can be added to
your queue even before its tracks are read), which album disc a CD is, and its
AccurateRip result with **Check now**. An import's **⋯** menu offers **Run
this import again** (the saved originals, no upload), **Replace with new
files** and **Delete these files…**; the first two show what will change
before anything starts, and the current files stay until the replacement is
stored. Below the imports are the album's extra formats, **Add files** (it
opens Add with the entry chosen), the imports you started (each with its
**Import details**: steps, errors and server folder clean-up), and **Expert
checks**, closed at the bottom, which starts with the checks recorded so far
and their outcomes. Above the tabs, a strip lists what the entry
still needs from you, the same reasons Review shows. Each button there either
does the fix (such as **Accept as is** or **Retry**) or opens the place to make
it (such as the cover on **Identity**, **Edit tracks** on **Overview**, or an
import in Activity). The page's **⋯** menu has **Remove or delete…**: hide the
entry, delete only its files, or delete everything, each with a confirmation.
While imports or other work run, a line at the foot of
the sidebar says so and opens **Activity**. Settings groups what is yours, what
belongs to the chosen collection and, for administrators, the server.

## Play music

Every supported original plays: the server converts CD audio and WAV while it
streams. Extra formats (FLAC or Opus copies kept beside the originals) are optional.
To make or manage them, configure the [encoders](configuration.md#audio-encoders) and
open **Settings → This collection → Storage → Open extra formats**, or an album's
**Files** tab.
See [audio support](audio-preparation.md).

On an album's page choose **Play** for the whole album, **Play disc** or a track's
**Play**. Play replaces your queue; **Add to queue** appends. The player keeps running
while you navigate. A game's page offers **Play soundtrack** in the same place.

To correct track titles, numbers, disc numbers or which version of a track plays,
turn on **Edit tracks** above the album's tracks on its Overview tab and save.
Several imports can share a disc number when they are copies of the same disc
(two rips of disc 1, say); the album then asks which one plays, and the others
still play on their own.

The site follows the system color theme; **Settings → Appearance** overrides it
for this browser.

## Connect Trash Amp

In Trash Amp, open **Settings → Servers**, enter the server URL and choose
**Connect / Reconnect**. For normal trusted HTTPS, leave **Owner-provided trust file**
empty. For a self-signed server, download its public certificate under **Settings → You
→ Devices and apps** (any signed-in account can), compare its SHA-256 with the server's
startup output, and enter its path. Never copy the private key or disable certificate
checks.

Approve the app with the displayed link, or enter its code under **Settings → You →
Devices and apps → Connect an app**, while signed in as the intended account.
The app gets its own revocable access. Trusting the certificate in Trash Amp does not
make browsers trust it.

## Troubleshooting

| Symptom | Check |
|---|---|
| Login reports `origin_not_allowed` | Open the exact configured address, or add its origin to `allowed_origins` and restart. |
| Management pages are missing | Use a private listener, or enable the public exposure setting. |
| "You do not have access to this resource" | Check the account's collection role. Exposure never grants permission. |
| Certificate warning | Use a hostname covered by a browser-trusted certificate. |
| Extra formats can't be made | Run `doctor`, check encoder paths, restart after config changes. |
| Names or covers can't be looked up | Check `musicbrainz_user_agent` and the error shown. Typing names by hand still works. |
| An import or extra format failed | Read the error and fix the cause before retrying. Keep the source folder and its filenames intact. |

For development checks see [testing](testing.md).
