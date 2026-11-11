# DVD archive intake and inspection

This document records the design proposal. See [DVD archives in Video collections](dvd-video-ingest.md) for the implemented workflow and current limits.

Milestone 1 design proposal for review, 2026-11-11. See the [DVD milestones](dvd-video-milestones.md#1-preserve-and-inspect-a-disc) and [research](dvd-video-research.md#getting-an-archive).

A curator brings an ISO or a DVD folder they already captured. Collector preserves the supplied files, records how they were obtained when evidence is available, and inventories the DVD structure. The curator can leave it unattached or associate it with an entry and a specific disc. If the image is encrypted or damaged, the curator can import a separately supplied whole-disc copy for future playback and see what Collector could establish about each source.

## Collection and archive model

| Record | Meaning in DVD intake | Example |
| --- | --- | --- |
| Collection and module | **Video** is a collection type available at creation. One video module owns it, with DVD-Video as the first supported inspection format. A capture lives in this collection from intake onward. | Home Video |
| Item and optional Work or Edition | The entry people browse. Catalog identity can be added later. | Example Series, Season 1 |
| Specimen → Component → Carrier | One physical copy of the set, its disc component, and that component's optical carrier. Record these only when a curator explicitly identifies them. | Copy A → Disc 2 → optical carrier |
| Capture and preservation representation | One submitted package and the exact bytes Collector committed. An optional association connects the capture to the inventory above. An independent repeat dump is another capture, even for the same carrier. | Raw image of Disc 2, saved with its read map |
| Capture evidence | Original logs and maps plus separately recorded observations derived from explicit inputs. | Read map reports 24 unreadable sectors within its stated extent |
| Supplied copy and relationship | A separately imported capture with its own preserved bytes and a typed relationship to the original capture's exact representation. | Decrypted ISO supplied for use with the Disc 2 image |

A single-disc folder is one package. A season set can have several separately imported captures attached to distinct carriers on one specimen. An ISO's internal file tree is a view of the image. It does not create stored-file records for every internal file. An imported folder retains its declared relative names and tree, including any DVD-ROM extras. The existing safe relative path and archive publisher can carry those files. The DVD module classifies the disc root and validates its layout. See [safe package names](../crates/collector-store/src/files.rs).

Propose a stable `org.junk.video` module binding and a **Video** option in the existing collection setup. Work, edition and inventory fields describe the release and any physical copy. Format and inspection capabilities describe each representation. This leaves room for DVD and Blu-ray captures and digital downloads in one Video collection without assigning every Video item an optical carrier or changing the collection's type when new formats arrive. Milestone 1 qualifies DVD-Video discovery and inspection. Explicit preservation-only intake remains available for other supplied packages under the existing eligibility rules.

### Package boundary and provenance

- **ISO intake.** Accept one selected image plus explicitly reviewed companions. Several ISO files in one directory need separate package roots or explicit assignment. A basename match can suggest a sidecar without deciding where it belongs.
- **Folder intake.** Accept a selected DVD root containing one `VIDEO_TS` directory, or a selected `VIDEO_TS` folder with its parent unavailable. Show which boundary was selected. Preserve submitted extras under the full root. Record the scope as the supplied folder when files outside it were never available. Discovery shows excluded or unassigned files and requires review for competing roots, path collisions or a file used by multiple packages.
- **Member roles.** Freeze the role of each declared file in the intake plan and persist it in a versioned DVD manifest bound to the published representation. Roles distinguish disc input, DVD-ROM extras and capture sidecars. Preserve exact names and bytes for all reviewed members through the same commit. Pass only the required disc members to the DVD reader. Never infer an optical disc type from an extension alone.
- **Original evidence.** Preserve capture logs, read maps, checksum lists and other explicitly supplied sidecars byte for byte. Default diagnostic files to curator visibility because their contents can include local paths or drive details. Keep any supplied CSS material under the same restriction and treat it as opaque in this milestone. Show its access scope before import. Later evidence can be added as a curator-visible Capture attachment, pinned to the exact representation it describes, with its own digest. Adding evidence should not revise the original package inventory.
- **Structured observations.** Use a representation-scoped processing observation for facts derived from the archive or a sidecar. Bind the algorithm version, exact input digests, source extent and coverage. Keep operator statements as attributed assertions, including capture date, tool/version, drive or treatment when supplied. Keep import time separate from capture time. An unsupported or malformed log stays downloadable by authorized curators. Only a qualified parser may turn it into a coverage result. See the [processing observation model](../crates/collector-core/src/processing.rs) and [source-bound evidence ADR](decisions/0006-source-bound-evidence-and-coverage.md).

| Status shown to the user | What supports it |
| --- | --- |
| **Original saved** | The committed bytes match the reviewed intake, including any recorded source checksum validation. This applies to both a good dump and an image containing filler. |
| **Capture coverage unknown / gaps reported / read map reports complete** | An attributed operator report or a supported map over an explicit logical extent. Uncovered or unreadable ranges stay visible. A complete map is a report of reads, with independent agreement recorded separately if available. |
| **Structure inspected / partial / unsupported** | The inspected source and checks actually completed. Title duration, languages and track flags are labeled as declared when derived from control files. |
| **CSS indicated / unreadable video / copy available** | The diagnostic result or presence of a separately supplied source. Structure inspection alone does not establish successful decoding or browser playback. |
| **Association confirmed by curator** | A revisioned curator action. Any observed structural agreement remains a separate result. |

### Why import a supplied copy separately?

Use the regular intake and archive publication path for the supplied bytes. The whole-disc copy may have been made directly from the physical DVD, rebuilt from the image, or supplied with incomplete provenance. The existing representation `source` field is local to one capture, and its derivative roles describe lossless or lossy outputs. The existing conversion profile models audio encodes. A new representation under the original capture would fit a later Collector-managed transformation with known input and recipe. A separately supplied package needs to keep its own capture history and an explicit relationship. See the [capture and representation types](../crates/collector-core/src/lib.rs) and [current import publisher](../crates/collector-store/src/provisional_imports.rs).

Propose a small portable DVD relationship record owned by the supplied copy. The relation binds the supplied copy's representation and the target original's representation in the same collection. It records the curator's stated origin, transformation and any relevant tool/version. The default is **Same disc, method unknown**. A curator can instead declare **Made from this image** or **Captured from the same physical disc**. Those are attributed statements. A structural comparison may record compatible or differing title, chapter or stream layouts, with its coverage. An identical IFO fingerprint alone cannot establish equivalent video bytes or repair the raw image's unreadable sectors.

Review and freeze both endpoints before upload. Publish the new capture and accepted relationship at one archive commit point. If the target changes or disappears before commit, keep staged bytes and offer to review the target again or preserve the copy unattached. If a supported comparison later disagrees, show the mismatch and keep the copy out of automatic source selection. A curator can correct or unlink a relationship by revision without deleting the files or earlier observations. A confirmed association may establish a physical link only when the curator explicitly supplies it. Reindex and portable export must preserve the relationship and referenced records. A copy supplied alone enters as an ordinary original, with its provenance recorded. It can be linked later.

## End-to-end flow

```mermaid
flowchart TD
    A["Add or import / existing entry / inbox"] --> B["Choose ISO or DVD folder"]
    B --> C["Review disc root, members, evidence and destination"]
    C --> D["Upload or copy"]
    D -->|Interrupted| E["Resume reviewed inventory"]
    E --> D
    D --> F["Commit archive"]
    F --> G["Open DVD archive"]
    F -->|Inspection requested| H["Inspect stored source in Jobs"]
    H --> G
    G --> I["Attach to entry or specific disc"]
    G --> J["Add supplied whole-disc copy"]
    J --> K["Review target and provenance"]
    K --> L["Import and inspect copy independently"]
    L --> G
```

A new user starts from **Add or import** and picks a DVD-capable collection, or creates one through the existing collection setup. **Import into this disc** from an existing entry or carrier preselects its collection and destination. Inbox selection goes through the same review with **Copy from inbox** in place of **Upload**. A curator can choose **Leave unattached**, **Attach to existing**, or **Create entry**. Creation requires a display label, which can start from the package name. A separate explicit choice records physical inventory. If left unattached, the archive is reachable from the import receipt and from a collection-scoped **Unattached captures** view, including after reindex on a restored archive.

| Screen | Proposed layout and controls |
| --- | --- |
| **Choose source** | Reuse the intake page. Source choices are files, folder and configured inbox. Put ISO or folder selection first, with a compact capture help link. Show the detected package and every unassigned file before moving to review. A copy initiated from a disc detail pins the target in the header. |
| **Review DVD archive** | On desktop, put the source tree and sidecar assignments on the left and destination plus inspection choice on the right. Show file count and total bytes before confirmation. Use a compact list on mobile with expandable folder contents and filename wrapping. **Save and inspect** is the default. **Save originals only** permits preservation when analysis is unavailable or unwanted. |
| **Import progress** | Reuse the focused Work & history view. Show upload/copy bytes, archive commit and inspection as separate rows. Before commit, show **Resume upload** or **Cancel import** as applicable. After commit, show **Open archive** immediately, even if inspection is pending. **Cancel inspection** and **Retry inspection** affect that Job. Use phases with unknown duration where a percentage cannot be computed. |
| **DVD archive detail** | Make this a capture-addressed page, also linked from the Item's **Discs** or **Files** view. Show the archive name, optional collection association, and separate preservation, capture coverage and inspection summaries. Use **Titles**, **Files & evidence**, and **Related copies** sections. Expand a title for chapters, angles and declared tracks. Show the selected representation above the table so a copied DVD's title list cannot be confused with the original's. Expose **Attach to entry**, **Retry inspection**, **Download original** and **Add supplied copy** only where permitted. |
| **Add supplied copy** | Reuse source selection and package review. Show the pinned original, the new package and a short provenance form. Tool, date and notes can be left blank. On return to **Related copies**, show one row per supplied copy with independent inspection and relationship status. A mismatch offers **Review link** and opens the copy's own archive detail. |

Keep curator actions beside the state they change. Keep pending changes visible if a destination changes before submission, and require fresh review of the affected destination while retaining the chosen files. On small screens keep source, state and next action in that order. Keyboard users should reach disclosure controls, upload resumption and error recovery in the same order, with focus moved to the new review or error summary. A browse-only viewer receives the same authorized archive projection without curator-only file names, details or controls.

## Bulk intake from disk or upload

The existing Imports workspace has batch discovery, saved drafts, a per-package ledger, and resumable uploads. Reuse that workspace and the single-DVD intake contract. The proposed additions are Video package discovery, DVD review fields and a Video destination policy. The current bulk destination model contains album/copy grouping and cannot be reused as-is for unattached DVD archives. See the [current bulk intake service](../crates/collector-app/src/bulk_intake.rs) and [Imports workspace](../web/src/library-imports.tsx).

| Where the files are | Proposed entry point and behavior |
| --- | --- |
| **Disk attached to the server or a mounted share** | Put the files in a configured inbox and select it in **Imports**. Review packages and start a server-side copy. Once accepted, the copy and inspection can continue with the browser closed. |
| **Disk attached to the user's computer** | Select a parent folder in **Imports**. The browser sends relative paths and sizes for discovery, then uploads the reviewed files in resumable chunks. For loose files, support selecting several ISOs with explicit sidecar assignments. Select a folder for DVD trees so their relative paths are retained. Keep the browser open during transfer. After interruption, reopen the saved batch and reselect the original folder or unfinished package files to resume. |

Discover one package per ISO or DVD folder root. For example, a folder containing `film-a/disc.iso`, `series/disc-01/VIDEO_TS/` and `series/disc-02/VIDEO_TS/` yields three review rows. Keep DVD-ROM extras with their enclosing disc root. Suggest sidecar matches from unambiguous paths and names. When two images could own a read map or a root contains both a DVD folder and an ISO, require explicit assignment. Show unsupported and unassigned files separately so a batch cannot silently omit a selected package or treat a digital video or Blu-ray folder as a DVD. Discovery reads the declared inventory and does not hash image payloads.

**Review layout.** Show one row per disc with its source path, format, size, evidence and destination. Expand a row to inspect its files or change an assignment. Apply **Leave unattached** and **Save and inspect** to selected rows by default. Let the curator choose **Save originals only**, create separate named entries, or attach selected rows to an existing entry. Where several packages belong to one set, let the curator choose that entry once and assign each row to its existing carrier. An Item-only attachment remains available when the physical copy is unknown. A supplied copy can target an already saved archive explicitly. If the target is also in the batch, preserve both independently and link them after commit. Filenames and folder names are suggestions for review.

**Execution and recovery.** Save the reviewed batch before transferring files. Give each row its own stable import and capture identity, and commit each package independently. Show total progress and per-row states such as **Waiting for upload**, **Original saved**, **Inspection partial** and **Needs review**. A conflict or failed inspection on one row leaves successful rows available. Retry only the affected row or its inspection. Cancel remaining work without undoing committed captures. Reuse the current transfer, queue and storage bounds, and qualify batches with DVD-sized payloads as well as large file inventories.

## Implementation boundaries to settle before coding

**Intake.** Reuse signed plans, safe path validation, resumable chunks, work receipts and the publisher. The low-level import model already permits an empty association. Guided ingest currently expects a target Item and can create physical defaults. Add an explicit DVD destination in the shared application policy so the blank association is intentional and persists through retries. Keep existing module behaviors for existing callers. Plan against names and lengths, reject path or membership ambiguity before copying, and verify bytes in the established publication path. Use the standard inbox cleanup workflow only after the relevant archive publication is established. See [guided intake](architecture.md#focused-intake-and-work-navigation).

**Inspection.** Start with a narrow libdvdread-backed DVD structure adapter behind the module and application ports. Queue inspection after archive commit so a missing parser, crash, malformed control table or cancelled scan has an independent outcome. Process under a read-only, bounded adapter with validated exact inputs and a versioned result envelope. Retain per-title coordinates, declared properties and explicit omissions. Publish only from a current claim against the recorded source. Prefer the collection-scoped processing observation envelope. The older `Evidence` presentation requires an Item ID, so the unattached DVD path needs a capture-addressed read projection or a change to the owning boundary. A fabricated Item would distort the collection graph. Work, browse and availability read projections only.

**Relationships and visibility.** Use one writer and the existing receipt and recovery rules for copy publication, association changes and evidence attachment. Bind commands to the reviewed collection, endpoint IDs and expected revisions. Check archive routes, sidecar bytes, derived summaries and worker commands against both listener exposure and collection roles. A copy relationship confers no additional access to either endpoint. Redact private source details from viewer projections and public responses. Preserve legacy module data and keep all supplied representations accessible according to their own authorization.

## Acceptance for the first delivery

1. **Preserve an ordinary disc.** Import an ISO with a map and a folder with nested DVD-ROM extras, including two files with the same basename in different directories. Compare exported bytes, names and folder shape to independent inputs. Browse the exact title/chapter inventory on a known fixture. Verify that discovery and progress queries don't read the image payload.
2. **Import without catalog or physical identity.** Leave the ISO unattached, reopen it from the collection after reindex, and associate it with Disc 2 of an existing specimen. Preserve the representation and observation identities. A same-name second disc or a stale target must require review. No physical copy should be created from a file upload alone.
3. **Preserve an incomplete disc.** Use a known map with an unreadable range and a corrupted IFO fixture. Verify that original bytes and sidecars survive the failed or partial analysis. Retry inspection after cancellation without repeating the import. Compare states before commit, after commit and after restart.
4. **Add a supplied copy.** Import a whole-disc copy with a known relationship and a second fixture with an incompatible layout. Verify independent inventory, explicit provenance and mismatch handling. Reopen after restart and reindex, then correct or remove the link without deleting either archive. Exercise response loss or a target revision conflict at publication.
5. **Check the real screens and permissions.** Walk the browser and inbox paths on desktop and narrow layout. Confirm keyboard recovery on upload and inspection errors, authorized download, denied curator actions, and protected sidecar names and bytes. For any advertised CSS capture recipe, inspect the supplied playable backup with the physical drive disconnected.
6. **Create a Video collection and import a batch.** Start both browser and inbox batches with an ISO and two folder-based discs. Resolve an ambiguous sidecar in review. Attach two rows to different carriers of one existing entry and leave another unattached. Interrupt browser transfer, then resume with the original selection. Close the browser during accepted inbox work. Verify that a failed row can be repaired independently, no unwanted physical copies are created, and all successful rows are available after reindex.

The main design choice is whether a supplied copy gets its own capture or a new externally supplied representation role under the original. The separate-capture proposal follows today's import ownership and retains uncertain provenance. The representation alternative would simplify grouping but needs a new import-to-existing-capture path and a distinct role whose meaning survives reindex and export. Either option needs explicit handling of unattached captures, private evidence and atomic publication.
