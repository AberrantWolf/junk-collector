# From import to finished entry: one flow

Status: mostly implemented; not yet reviewed by the owner.

Built: one reason policy for list rows and the entry page's problem strip,
with levels and accept-as-is; game reasons, with catalog waits grouped per
system; Review (tabs, counts, reasons on rows, blocked entries first, lists
that load as they scroll, rows that open a fix panel beside the list with a
link to the entry page where their first reason is fixed, and queue mode on
the entry page); Add to library as
the one importer (the Library dialog and an entry's Files tab hand off to it),
with decision-first package review, album suggestions before import, Save
originals only and a Needs you group per batch; Activity without import
batches; the media dock; live-playable originals no longer flagged; Saved
formats with origins, partial detection and removal that frees disk space; a
game heading and Soundtrack label on entry pages.

The server is now the one source of "what needs a person": every reason on an
entry, in the Review list and on the entry's own review, comes with its level,
a plain sentence and the ways out that can work (see
[Reasons come from the server](#reasons-come-from-the-server)).

Not built yet:

- The player code still ships in the main bundle, because it shares the play
  queue's state with the rest of the app.
- Review rows still open the entry for most ways out; the Review and entry
  pages are being rebuilt on the server's reasons.

This proposes how bringing things into the library *should* work, from picking
files to having a correctly named album or game with artwork. It is not a list
of small fixes to the current Imports and Metadata screens. It is based on the
current web code (`library-imports.tsx`, `guided-ingest.tsx`,
`library-metadata.tsx`, `metadata-review.tsx`, `library-activity.tsx`) and on
how the server decides what "needs attention".

## What goes wrong today

### 1. "Needs attention" means two different things

The Imports screen and the Metadata screen each count problems, but they count
different things and never show each other's results.

| Screen | Counts as needing attention |
| --- | --- |
| Imports (per batch) | A package the server refused, a failed import step, a failed automatic metadata lookup, or failed audio preparation |
| Metadata (per entry) | No name, no artwork, more than one possible match, incomplete online info, no match, a failed lookup, your manual name differing from the match, or a possible album group |

So an import batch can say "0 need attention" while every album in it has an
unconfirmed match. And when a batch does say "3 need attention" because
automatic lookup failed, you can only fix that on the Metadata screen, which
doesn't know which import the entry came from.

### 2. The thing you care about is the album, but the screens are built around batches and jobs

You think "did *Harbour Lights* come in right?". The Imports screen answers "batch
from 14:02, 40 packages, 38 originals saved, 2 need attention", and you have to
open the batch and scan 40 rows to find the 2. The **Review import** dialog then
shows the import's internal steps (copying, analysis, publishing), file
analysis notes and technical IDs. Most of what it reports can only be fixed
somewhere else.

### 3. The same work shows up in too many places

An import can be started from the **Add / import** dialog in the Library or from
the **Imports** page. These are two different importers with different options.
Once it's running, the same import appears in **Imports**, in **Activity**
("Import batches") and in **Work & history**. Fixing the result happens in
**Metadata**, or in the entry editor's **Advanced** tab, which has its own
"Manual import review" and "Processing history". Nothing says which of these is
the place to look.

### 4. Metadata rows don't say what's wrong

The server already stores, for every entry, which problems it has (the
`metadata_health` table keeps one yes/no flag per reason). But the list rows
(`MetadataCareEntry`) don't include those flags. A row only says "Unconfirmed
names" or "Unconfirmed match". Missing artwork, no match, failed lookup and
name conflicts show nothing. The only way to see the reason is to filter by it
or open the entry.

### 5. Nothing can be marked "this is fine"

If an album truly has no cover, or you deliberately renamed it, it stays in
"Needs attention" forever. A to-do list that can never be emptied stops being
trusted, and real problems get lost among permanent ones.

### 6. Paging you have to remember to do

- Import batches: 50 at a time, then **More imports**.
- Packages inside a batch: 32 at a time, then **More packages**. The page also
  reloads every page you've opened, one after another, every 2 seconds.
- Before starting an import, packages are reviewed 32 at a time with
  **Previous / Next packages**.
- Metadata entries: 50 at a time, then **More entries**.

When you're checking whether an import finished, a problem on row 33 is
invisible unless you think to click.

### 7. The entry fix panel puts tools before answers

The Metadata panel opens with a search tool, then title and subtitle mode
switches, then the list of matches, then artwork. The "Needs attention" box is a
plain bullet list with no link to the part of the panel that fixes each item.

## The proposed model

### The album or game is the unit, not the batch

Every incoming thing becomes one **entry** with one status, computed by the
server from *both* the import side and the metadata side. Batches still exist,
but as a filter ("show what came from this folder"), not as the main list.

### One status per entry, in plain words

Status moves forward through these stages. While an entry is being saved, its
row names the step it is on, in words that say what is happening, the same
words on Review rows, Activity and the import panel (`import-step.ts` picks
the step for every screen; the words are in `presentation-labels.ts`). The
step comes from the server: the import's phase, where its files come from (an
upload or a server folder), and its tasks, running first. The first task names
the step, and when it is queued the status says the step is waiting its turn
("Waiting to copy files from the server folder"). Activity gets the same first
task for each working import. A row shows one status, not a list of tasks;
the per-task lines stay on Add and in the import's detail, whose step cards
follow one rule from the same words: what is happening while a step runs,
that it finished once it succeeded ("Files copied from the server folder"),
and the step's name beside its state when it hasn't started, failed or was
skipped. When an import both failed and stopped arriving, it reads as failed
on every screen and in its reasons. A browser upload is "Uploading files" while it arrives
and "Waiting for files" once the server says it stopped (nothing arrived for a
while), on Review, Add and Activity alike: the import summary's
`upload_stopped` and Activity's status (for guided imports and imports made
by hand alike) read the same server rule. It can be
resumed either way.

A guided import is working until it is settled, cancelled or stopped. Between
its analysis and its save it passes through "awaiting review" on its own (the
server fills in the choice and queues the save), so it is never **Needs you**
there; it says "Waiting to save originals". Review's lists and counts, its
rows and Activity's status column read the same server rule. The browser says
**Needs you** only when the server lists the import's reasons. An import made
by hand whose files are in waits for the person to choose **Check import**,
and says so.

1. **Waiting for files** – the upload stopped; reselect the folder to continue.
2. Saving the originals, one step at a time: **Uploading files** (or copying
   from the server folder), **Analyzing files**, then **Saving originals**.
3. The tasks that follow: looking up names and covers, making the extra
   format, checking CD audio with AccurateRip.
4. One of:
   - **Added** – nothing left to do.
   - **Needs you** – with the specific reasons.
   - **Couldn't import** – with the reason, and whether the originals were
     saved anyway.

Two facts are always shown separately, because the project already treats them
as separate claims: **are the original files safely saved?** and **do we know
what this is?** A small "originals saved" mark next to every row means a
naming problem never looks like data loss, and data loss never hides behind a
naming problem.

### Problems come in three levels

Not every reason is equally urgent. Putting them in one list is part of why the
list feels endless.

| Level | Reasons | Shown by default |
| --- | --- | --- |
| **Blocked** | Discs need numbers, album playback needs attention, choose the main file | Yes, at the top |
| **Decision** | No match, several possible matches, lookup failed, an import stopped or waits, other work failed, no audio, your name differs from the match, possible album group, an extra format you asked for only partly worked | Yes |
| **Polish** | No cover, incomplete online info | Behind the "Also show nice-to-haves" switch |

### Reasons come from the server

Reasons and ways out are stable string codes. Each collection type's module
supplies its reasons and their words (`ReviewCatalog` in
`collector_modules::review`, implemented beside each type), so adding a type
adds a module and edits no shared table. Shared code produces only the shared
reasons (import stopped, no name, lookup failed and so on), and a type shows
one only if it lists it. Each reason the API returns (`ReviewReasonView`)
carries:

- `code` and `level` (blocked, decision, polish, setup);
- `label`, a few words for chips and filters, and `sentence`, a plain sentence
  such as "No audio found in this folder (1 text file). The files are saved.";
  raw error text never goes in the sentence, only in `detail`;
- `ways_out`, each an action code and its label, listing only fixes that can
  work; every reason has at least one. "Retry" appears only when running the
  step again can change the outcome; "Delete" only when the stopped import is
  the entry's only one, otherwise "Discard this import";
- `import_id` or `job_id` when a way out acts on an import or a failed job, and
  for "Discs need numbers" on the entry's own review, `discs`: each import with
  its folder, track count, current and suggested number, for the form.

Every warning-like state the server reports is classified once, in
`collector_app::review_states`: either a person must decide (a reason with
words and ways out) or it is a neutral fact that must not look like a warning
(an earlier failure a later run replaced, AccurateRip "not in the database", a
summary the server is still building). The match there is exhaustive, so a new
status can't be added without classifying it, and every state that needs a
person names a test that drives it through the real import, lookup or edit
and takes its way out. A state no real input reaches for the people who use
Review is a fact, not an untestable reason: album tracks that can't play
(only a listener the files aren't shared with sees that) and the identity
label itself, since whether naming needs a person is the naming reasons'
call (no name, no match, several matches, waiting for a catalog).

Album playback says which kind of problem it is, and each kind has its own
way out: imports that need disc numbers ("Number the discs"), CDs not yet
placed on discs of the release ("Choose the release", "Choose the discs"),
an import whose tracks were never read ("Read the tracks" when files were
saved without reading), or several imports of one disc ("Choose what plays").

Reasons are worked out in the same step as the facts they rest on: saved with
the entry whenever it or one of its analysis or AccurateRip results is saved;
read from import, job and integrity rows when listed; and, for album playback
and how CD imports fit the release, saved with the entry's Library summary for
that exact version, never read from an older one. Review's rows, counts, order
and the entry's own review all read the same saved state.

An import that became an entry is a reason on that entry, one reason per
import; only an import that never became one has its own row, whether it
stopped, waits for a choice or lost its upload. An entry whose import is still
working is not under Needs you. A Library row carries one small mark exactly
when Review lists its entry under Needs you, for curators, naming the most
urgent reason; viewers see no mark.

Discs of an album made of several imports are numbered from their tags when no
other import claims the same disc, otherwise from folder names ("Disc 2",
"CD2") when they are distinct, otherwise in the order the person saw the
folders. Anything else is left for "Number the discs", with what is known
prefilled; nothing is guessed and nothing already saved is rewritten.

"These are separate" is recorded on the entry (`separate_entries` in its
metadata authority, so it survives a rebuild) and covers every entry the
person was shown: none of them is proposed with another again, and automatic
grouping never merges them. Grouping them by hand still works. "Keep as files
only" accepts "No audio" (or audio that can't play yet) for the entry's
current files; the entry then shows "Files only, nothing to play" as a plain
fact.


### "This is fine" is a real choice that's remembered

Each Decision or Polish reason can be accepted as it is: "no cover exists",
"my name is correct", "these are separate albums". This is saved as one of your
manual choices, so a later automatic refresh keeps it, like manual names do now.
It is tied to what the entry looked like when you accepted it: if a new disc is
added or the match changes, the reason comes back. Blocked reasons can't be
accepted, only fixed or discarded.

## Proposed screens

### Sidebar

```
Library
Lists
Add                     (the one importer)
Review              12  (count of entries that need you)
Settings

● 2 imports running     (only while something runs; opens Activity)
```

**Imports** and **Metadata** go away as separate pages. **Review** replaces both.
The Library's **Add** button opens the Add page, not a second importer in a
dialog. The email connection, extra formats and Activity are reached from Settings;
administration, collection access and account settings are sections of the
Settings page instead of dialogs.

### Review: the queue

```
Review                                   Collection: Shelf & stereo ▾
┌──────────────────────────────────────────────────────────────────┐
│ Needs you 12 │ Working 23 │ Done recently 140                     │
└──────────────────────────────────────────────────────────────────┘
Reason: [Any ▾]   [ ] Also show nice-to-haves (31)

■ BLOCKED
 ▢ [art] Live at the Hall (disc 2)    ⚠ Upload stopped     [Resume upload]
 ▢ [art] mystery_dump_07           ✕ Couldn't import · originals saved
                                     Not a recognised disc image [Open]
■ NEEDS A DECISION
 ▢ [art] Harbour Lights                ? 3 possible releases [Choose]
 ▢ [art] Untitled (track01.flac…)  ? No match found      [Search]
 ▢ [art] Night Songs / Night Songs… ⧉ Possibly one album  [Compare]
```

- The tabs are counts from the server, so you see at a glance whether anything
  is still running, without opening batches. Each count is read under the
  same filters as its list (search, reason, catalog wait, one import), so the
  number always matches the rows.
- **Needs you** is one list: an import that never became an entry is its own
  row; any other import's trouble is a reason on its entry's row. Nice-to-haves
  join it behind a switch. The reason filter offers the collection type's own
  reasons, one group per type across collections.
- "Showing one import only" (from Add) narrows every list and count on the page.
- **Working** updates by itself, has one progress bar per running import
  and per entry, and drops entries into **Added** or **Needs you** as they
  finish. It never needs paging because it only holds what's moving.
- **Done recently** is the reassurance list: the entries that came in cleanly,
  a grouped album as one row, each opening its entry page.
- Rows show the reason and one main action, so most fixes are a single click.
- Selecting several rows allows bulk actions: retry lookup, accept as is, group
  into one album.
- Long lists load more rows as you scroll, with "Showing 50 of 312" at the top.
  Nothing is hidden behind a button you might not notice.

### Review: the fix panel

As built, a Review row opens a panel beside the list made of the entry
page's own parts: its problem strip, the Identity tab's name, match, search,
cover and album grouping, and the Files tab's import history with import
details. Fixes that live only on the entry page (tracks, extra formats, an
import's files, copies) are strip buttons that open the entry page at that
place and say so. The row's "Open the entry page" link and the panel's
button open the entry page where the first reason is fixed. The proposal
below is kept for its reasoning.

Clicking a row opens one panel that handles *every* kind of problem for that
entry, whether it came from the import or from metadata.

```
Harbour Lights                                    originals saved ✓
Example Band · 1 disc · from "Music drop" import

What needs you
 1. Three releases match these 17 tracks.        ← jumps to section
 2. No cover yet.                                ← jumps to section

Which release is this?
 ┌ 1969 UK LP ──────────┐ ┌ 1987 CD ───────────┐ ┌ 2019 remaster ─┐
 │ 17 tracks ✓ lengths  │ │ 17 tracks ✓ lengths│ │ 17 tracks ~    │
 │ matches your files   │ │ disc ID matches ✓  │ │ 2 lengths off  │
 │ [Use this]           │ │ [Use this]         │ │ [Use this]     │
 └──────────────────────┘ └────────────────────┘ └────────────────┘
 Not here? [Search again]

Cover   [choices from the chosen release]  [Upload]  [No cover exists]

Name    Harbour Lights (from the release)  [Change]

▸ Import details (steps, files, retry, move to another entry)

[Skip]                                   [Accept and go to next ›]
```

- The panel starts with what's wrong, numbered, each linking to its section.
- Choosing a match is the main job, so matches are compared side by side
  *against your files* (track count, track lengths, disc ID), not as a long
  list of provider records. The raw field comparison moves under a details
  toggle.
- Name and artwork follow from the chosen match. Changing them is a secondary
  action, not two "Automatic / Manual override" mode switches.
- Import problems (stopped upload, failed step, wrong destination) live in the
  same panel under **Import details**, so the old **Review import** dialog is no
  longer needed.
- **Accept and go to next** moves through the queue, so working through 12
  problems is 12 decisions in a row, not 12 trips back to a list.
- The same panel opens from a Library entry's **Fix metadata** action, so
  there is one place to fix an entry no matter where you start.

### Add to library: one importer

```
1 Choose            2 Check                     3 Start
[Folder] [Files]    40 albums found             Automatic names & art  ☑
[Server inbox]      ✓ 36 ready                  Audio format: FLAC ▾
                    ⚠ 3 need a decision  ▸      [Start import]
                    ✕ 1 skipped (no audio) ▸
```

- One importer, used everywhere. It has the options from both of today's
  importers.
- **Check** shows a summary first at every size, and opens only the folders
  that need a decision (choose which files to play, label physical copies,
  choose which .cue or .toc describes a disc). The other 36 are one line each,
  with their details behind the row's menu. Start import and its options stay
  pinned to the bottom of the window, and warn only about what was asked for
  (which folders get no FLAC copy is said only once FLAC is chosen).
- The check step suggests "these 2 folders look like discs of one album"
  with **Group** and **Keep separate**, instead of asking you to type
  matching "album group" keys into text boxes. Other folders are grouped by
  ticking their rows and choosing **Group as one album**. A group shows as
  one row and is undone with **Ungroup**. A folder can be skipped (left out
  of the import, its files untouched), and purchase details are given once
  for all downloads instead of on each folder.
- After **Start**, the page follows that import (from either source) and the
  import continues on the server if you leave (except for browser uploads,
  which still need the tab open; the page and the upload bar say so only while
  an upload is actually running). When it is done the page says "Import
  finished: 6 added, 1 needs you" with a link to each group in Review, names
  folders that got no FLAC copy, and offers once to remove the imported server
  folders.

### Activity

Activity keeps the job history, worker state and bulk-operation logs for
diagnosis. It stops listing import batches as a third place to check imports.

## Games, music and future collection types

The flow above is shared: the same stages, the same three levels, the same
Review queue and fix panel. What changes per collection type is what
"identifying" means, which problems exist, how serious each one is, and what the
fix panel shows. The collection type (its module) should supply those, so a
books or video collection later adds its own reasons and panel sections without
another round of "album" wording leaking into it.

### How games differ

| | Music | Games |
| --- | --- | --- |
| What "identifying" does | Online lookup (MusicBrainz), then cover art | Checks the files against your saved game catalogs (DAT files); no online lookup |
| Main identity question | Which release is this? | Which game, system, region and version is this, and do all checksums match? |
| Evidence shown when choosing | Track count, track lengths, disc ID against your files | Checksum coverage (all checksums vs CRC only), system, region, version against your files |
| Automatic artwork | Yes, from the matched release | None. No game artwork source exists |
| Import decisions | Album groups, copy labels, which files to play, audio format | Main file (for example which CUE sheet), copy details (cartridge, box, manual) |
| Grouping | Discs of one album | Discs of one game (multi-disc games). Not supported today |

### Game problems and their level

| Reason | Level | Notes |
| --- | --- | --- |
| No main file, or several CUE sheets | Blocked | Needs a choice before analysis can run |
| Several catalog entries match | Decision | Choose one; show region and version side by side |
| Only a weaker match (CRC only, or partial) | Decision | Choose it or accept as is; never applied automatically |
| Format recognised but not supported (CHD, UNIF, compressed) | Decision | Originals are saved; name it manually and accept |
| No catalog loaded for this system | Setup | Not a problem with the game. See below |
| No cover | Polish | Upload a scan or photo of your copy |

**Setup gaps are one notice, not many rows.** If 14 PlayStation games are waiting
because no PlayStation catalog is loaded, Review shows one notice ("14 games are
waiting for a PlayStation catalog → Game catalogs") instead of 14 problem rows.
When the catalog is activated, those games are checked again automatically,
which the server already does.

### Places where games are treated like albums today

- **No cover is a permanent problem for every game.** The server flags any entry
  without artwork, whatever its type. Games have no automatic artwork source, so
  every game without an uploaded cover sits in "Needs attention" with no
  automatic fix.
- **Game identification results aren't reasons.** Unrecognised, ambiguous and
  CRC-only results show inside the Metadata panel, but the list's reasons are
  all music-shaped. A game with no catalog match usually shows up as "Missing
  name", which doesn't say why.
- **Music wording in shared screens:** Metadata rows say "No artist or edition
  details" for games. Activity says "N albums" for every batch. (The reason
  filter now offers only the reasons a collection's type uses.)
- **The entry detail view** has a tailored layout for albums ("Album details &
  files", a management menu, track list). Games get the plain leftover layout.
  A game deserves its own: system, region, catalog check result and coverage,
  copy completeness (cartridge, box, manual), and a soundtrack section when
  the disc has CD audio.

### The player bar

**Today:** the player bar shows when the selected collection or entry can be
listened to, when the "Playable audio" filter is on, or when the play queue has
any tracks. The queue is saved in the browser, so once you've queued anything
the bar stays on every page, including game pages, even when nothing is
playing. Game discs with CD audio also count as "can be listened to", so opening
such a game shows the bar too.

**Proposed:** a general media slot in the layout, which a player fills only
while it has something to show.

- The layout renders one `<MediaDock/>`. Nothing else in the layout knows about
  music.
- A player registers with the dock when it has something to show: music today,
  later video or an emulator. Each provides a compact view for the dock and an
  optional expanded view. Only one is active at a time, and starting one pauses
  the other.
- The dock shows only while something is playing, or was paused recently in this
  tab. Browsing music no longer forces it open; pressing Play does.
- When a saved queue exists but nothing is playing, a small "Resume queue (12)"
  button sits in the header instead of a full-width bar.
- The music player code loads only when first needed, so a games-only session
  never downloads it.
- A game with CD audio gets a **Soundtrack** section in its detail view. Playing
  it uses the same dock, and the dock disappears again when playback stops.
- An emulator would be a full-screen view rather than a dock. The dock would
  only show "Running: *game*" with a way back to it.

## Saved audio formats

### Not having FLAC or Opus is no longer a problem

The server now converts WAV, CD audio and the other supported originals to FLAC
or Opus while it streams, without saving anything. So every supported original
already plays. But several screens still treat "no saved copy in format X" as
something wrong:

- **Prepare audio** marks an album as needing attention whenever any track
  lacks the chosen format. Its sidebar description is "Make albums ready to
  play", which suggests albums can't play without it.

**Proposed:** a missing saved format is a neutral fact used for filtering
("albums without FLAC"), never a problem. Only two situations are problems:

1. **The original can't be played at all** (an unsupported or damaged file).
   This is a Blocked or Decision reason in Review.
2. **A saved format you asked for only partly worked.** For example, FLAC was
   made for 10 of 12 tracks.

### When a requested format only partly worked

The reason appears in Review and on the album, saying in plain words what
happened, which tracks, why, and that playback still works:

> **FLAC made for 10 of 12 tracks.** Tracks 4 and 9 are 32-bit float WAV. FLAC
> can't store float audio without changing it, so a saved FLAC copy isn't
> possible for them. They still play, converted live.

Then it offers the ways out that make sense for that cause:

| Choice | What happens |
| --- | --- |
| **Keep what worked** | The 10 FLAC tracks stay; the other 2 play from the original WAV. The reason is marked accepted and doesn't come back. |
| **Remove this FLAC copy** | Deletes the partial FLAC files for this album. Originals are untouched; everything plays from the originals. |
| **Use another format for those tracks** | For example, a saved Opus copy for the float WAV tracks. |
| **Retry** | Only offered when the cause can change: encoder missing, disk full, server restarted mid-run. Never offered for float WAV → FLAC, which will always fail. |

The same check should run **before** starting. When you ask for FLAC, the
confirmation already says "2 tracks are float WAV and will be skipped." Today
single tracks are checked like this, but a partial result after a batch or an
import still shows up only as "needs attention".

### A "Saved formats" view

This replaces **Prepare audio** in the sidebar (still shown only for music
collections). It lists albums that have extra saved formats besides their
originals, and lets you add, finish, swap or remove them.

```
Saved formats                                  Collection: Shelf & stereo ▾
FLAC 120 GB · 340 albums     Opus 128 18 GB · 410 albums     Opus 96 2 GB · 31
Show: [All ▾]  Format: [Any ▾]  Made by: [Anyone ▾]  Search: [          ]

 ▢ [art] Harbour Lights     FLAC ✓ 512 MB    Opus 128 ✓ 84 MB        [⋯]
 ▢ [art] Night Songs        FLAC ⚠ 10/12 · 2 float WAV               [Fix]
 ▢ [art] Live at the Hall   Opus 96 ✓ 40 MB  Opus 128 ✓ 61 MB        [⋯]

 3 selected · 637 MB    [Remove a format ▾]  [Add a format ▾]
```

- **What's listed:** formats saved in the archive because someone asked for
  them: one album, a batch, or the "Opus on import" setting, with a filter for
  each. Not listed: copies that clients keep for offline listening (Trash Amp,
  the browser), and the temporary output of live conversion. Those are caches
  their owners manage.
- **Filters:** format; status (complete, partial, failed); who made it (you, a
  batch, the import setting); albums with more than one Opus bitrate.
- **Totals** per format at the top, so you can see what is using space.
- **Actions**, for one album or a selection:
  - **Remove a format**: deletes that saved format, after a confirmation that
    shows the size and says the originals stay and it can be made again later.
  - **Finish**: make the missing tracks, if the cause allows it.
  - **Replace**: for example, swap Opus 96 for Opus 128. The old one is removed
    only after the new one is complete.
  - **Add a format**: the old Prepare audio action, now one action among others.
  - **Keep only one Opus bitrate**: clean up albums that have several.
- **What removal can never do:** touch originals. The server refuses to remove
  an original from this view.
- **Things that point at a removed format** must keep working. Play queues and
  playlists that named the FLAC copy fall back to the original. Trash Amp is
  told the copy is gone and switches to the original or another saved format.

## What the server would need

None of this changes how files or originals are stored.

1. **One status per entry, with reasons.** A summary the server builds from the
   import records (the step it is on, whether originals were saved, failed
   steps, upload stopped)
   and the existing metadata flags, plus failed audio preparation. Imports that
   failed before an entry existed need a row too. List rows include the reasons
   and their level. This is read from the existing databases, without reading
   file contents, so it fits the rule that browsing never hashes or reads full
   files.
2. **Counts per tab and per reason** for a collection, and optionally for one
   import, so the tabs and sidebar badge are cheap to show.
3. **Accepted reasons**, saved as manual choices and tied to the current state of
   the entry, so they come back if that state changes.
4. **A "what changed since" read** for the queue, so the page doesn't reload
   every visible page every 2 seconds.
5. **Reasons come from the collection type.** Each module lists its reasons
   with a label, a level and the fix-panel section that resolves them, instead
   of the web code keeping one hard-coded, music-shaped list. Game
   identification results (ambiguous, CRC-only, unsupported format, no catalog
   for this system) become reasons. Artwork counts as a problem only for
   collection types that say so.
6. **Setup gaps are grouped**: a count of entries waiting on the same missing
   catalog, per system, so Review can show one notice.
7. **Why each saved format exists.** Saved formats record their role, format,
   source and settings, but not who asked for them or why. Record that (one
   album, a batch, the import setting) for new copies. Existing copies show
   "made before this was recorded"; the server must not guess.
8. **A per-album summary of saved formats**: format, size, tracks made vs
   tracks wanted, and the per-track reason when a track can't be made. Read from
   the catalog, without reading audio files.
9. **A "remove saved format" command.** It writes a new revision of the
   album without that format and refuses if asked to remove an original. Space
   is freed by the existing cleanup. Play queues, playlists and Trash Amp offline
   copies that named the removed format move to the original.
10. **"Playable" means "the original or a saved copy can be played"**,
   including live conversion. Album playback readiness and the preparation
   list stop treating a missing saved format as a problem.

## Suggested order

1. Server: reasons in list rows, per-entry status, counts. Show reason labels
   on today's Metadata rows straight away. This is the cheapest big win.
2. Server and UI: "accept as is".
3. The **Review** page and fix panel, built from today's Metadata panel pieces.
   Retire the **Review import** dialog and the batch-member list.
4. One importer: merge the **Add / import** dialog's importer into
   **Add to library**, with the summary-first check step and suggested album
   groups.
5. Remove import batches from **Activity**.
6. Media dock: move the player behind `<MediaDock/>`, show it only while
   something plays, and stop showing music filters in game collections. This
   doesn't depend on the other steps and can happen any time.
7. Game detail layout, and game reasons from the module.
8. Stop flagging missing saved formats (readiness and Prepare audio). This is
   small and can go first.
9. The **Saved formats** view, with partial-result choices and format removal.

## Open questions for the owner

- Should **No artwork** count as Polish (hidden by default) for every type, or
  as Decision for music only? For games it should not be a problem at all
  unless you opt in.
- Do copies made by the **Opus on import** setting count as "asked for" (listed
  in Saved formats, with a filter), or as automatic and left out?
- Should multi-disc games be grouped like multi-disc albums, using the same
  grouping step with game wording?
- Should an accepted reason be stored with the collection (it travels with an
  exported archive, like manual names) or as private state on this server?
- Should games and music share one Review queue when you're viewing all
  collections, or should Review always be per collection?
- Decided: **Email receipts** is a source on **Add**. Recording a receipt leads on
  to adding the entry's files, and **Add its files** goes to the files first.
