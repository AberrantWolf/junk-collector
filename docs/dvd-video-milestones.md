# DVD-Video milestone proposal

Proposed 2026-11-11 for the video expansion in [HL-13](remaining-work.md#conditional-work-select-a-bounded-delivery-before-implementation). The [DVD-Video investigation](dvd-video-research.md) records library candidates, catalog observations and capture tradeoffs. Select an implementation milestone through the existing open-work queue.

The goal is to import a whole DVD once and use it two ways. **Play disc** follows the original menus and authored navigation. **Play title** opens a chosen film, episode or extra directly, with the option to keep a playable copy on a device. Automatic identification should save typing on known discs. Preview and review should make an unknown or ambiguous disc usable with a few choices.

| Milestone | What a user can do at completion | Depends on |
| --- | --- | --- |
| 1. Preserve and inspect DVDs | Create a Video collection, import one or more DVD archives, see what they contain, and recover the exact originals later | Existing intake and archive |
| 2. Preview and play a title | Find and watch a film, episode or extra in the browser, with control over tracks and chapters | 1 |
| 3. Identify and organize the disc | Get suggested names and episode mappings, review exceptions, and browse by accepted metadata | 1 for lookup, 2 for review |
| 4. Prepare and watch offline | Prepare confirmed titles in a batch and play completed downloads on a supported device | 2 for single titles, 3 for named batches |
| 5. Play the original menus | Open the archived disc in the browser and navigate it with the original menus | 1 for the archive, 2 for the title-list fallback |

The menu experiment can start once an inspectable fixture exists. Its result informs milestone 5 while milestones 2 through 4 deliver linear viewing. The first proposed browser target is the existing web app over its authenticated connection. Select one offline client at the start of milestone 4 and qualify that client end to end.

## 1. Preserve and inspect a disc

See the [detailed intake design](dvd-video-ingest-proposal.md) for archive ownership,
capture evidence, supplied copies, and the proposed screen flow. The first delivery
includes [bulk intake](dvd-video-ingest-proposal.md#bulk-intake-from-disk-or-upload)
through browser upload and configured inboxes. Video is the collection type.
DVD-Video is the first inspected format, with room for digital downloads and
Blu-ray in the same collection.

**Goal and feature.** A curator can import a DVD they imaged elsewhere, preserve the complete input, and see which parts Collector could inspect. Accept a logical ISO and a grouped DVD directory with a `VIDEO_TS` tree. Include a short capture recipe for an ordinary unencrypted disc and a supported protected-disc workflow once qualified. Accept capture logs, read maps and relevant sidecars as evidence attached to the capture. For CSS discs, the initial proposal is to preserve the image and accept a separately supplied playable backup, with its transformation and provenance linked to the original.

**Architecture proposal.** Reuse grouped intake, immutable archive publication and recovery. A capture can exist before a work, edition or physical copy is identified. Preserve DVD-ROM extras inside the supplied package, and retain exact file names and bytes. Give a DVD module ownership of interpretation and evidence, and use a bounded libdvdread adapter for structure reads. Separate the archive digest, capture completeness, structure results and playback eligibility. Key the inventory by representation and source revision. Use a cancellable Job for inspection, with bounded projections for browsing and separate claims for declared and observed properties. A readable control table is evidence of structure only. See [collection identities](decisions/0002-independent-collection-identities.md) and [evidence coverage](decisions/0006-source-bound-evidence-and-coverage.md).

**UI/UX requirements.** The intake review should show the package root, included files and sidecars, collection and optional physical-disc association. Let the user finish without a catalog match. Show preservation and inspection independently in Jobs and on the disc detail. The detail should expose the original, scan coverage, chapters, angles and declared tracks, with explicit reasons for an unreadable, partial or protected source. Retry inspection or associate a playable backup from that screen. Keep internal sector and program-chain coordinates in expandable details.

**Acceptance.** Import a known ISO and a grouped directory, then prove that export and reindex recover the original file inventory and bytes. A damaged or protected input should retain its archive and show the correct analysis or playback status. Exercise interrupted intake and retry without duplicate publication. Verify any advertised protected-disc workflow with the drive disconnected. Confirm that browse and status reads perform no whole-image scan.

## 2. Preview and play a title

**Goal and feature.** A viewer can open an unnamed disc, preview the likely feature or episode, choose a chapter, angle, audio track and supported subtitle mode, and watch immediately. A curator can save a title or chapter range and its default tracks for reuse, including when several episodes share one play-all title.

**Architecture proposal.** Introduce a video target resolver in the application layer. Resolve title, chapter range, angle and logical track choices against the selected immutable representation and scan. Preserve the distinction between a disc track and a tool's stream index. Use the same resolver for previews, live playback and later preparation. Evaluate a packaged FFmpeg build with `dvdvideo` as the extraction and streaming adapter, and compare difficult scans against HandBrakeCLI and a native DVD player. Serve browser-compatible media through a bounded playback session. Cancel superseded requests and release the encoder when the viewer closes or switches playback. Start with sequential titles and explicit chapter ranges. Classify paths the adapter cannot reproduce and make that result visible. See [playback delivery](decisions/0014-playback-delivery-separate-from-integrity.md) and the [demuxer findings](dvd-video-research.md#watching-a-title-without-a-dvd-player).

**UI/UX requirements.** Provide a title list with duration, chapter count, likely content type and track summary. Offer thumbnails or chapter previews, audio audition and a sample subtitle cue where available. Show unknown language, same-language alternatives and observed forced cues without guessing their roles. Show the effective selections before play and let the viewer change them. Keep a viewer's selection for the current session separate from a curator's saved defaults. Playback should support chapter jumps, cancellation and recovery from a failed stream without losing the selection.

**Acceptance.** In a real browser, play a known chapter range and seek within it. Verify the selected angle, audio and subtitle cue against an independently inspected fixture. Include a play-all title and two tracks with the same language so a longest-title or first-track shortcut fails. Check aspect ratio and cadence on representative PAL and NTSC material. Exercise an unsupported title and a superseded stream, including encoder cleanup. Confirm `dvdvideo` and actual playback in the runtime used for acceptance.

## 3. Identify and organize the disc

**Goal and feature.** A curator can accept a prefilled disc and episode mapping in one pass, correct only the ambiguous rows, and find accepted films, episodes and extras by name. Unmatched discs remain inspectable and playable through the same title list.

**Architecture proposal.** Start with TheDiscDb's libdvdread-compatible disc ID, using an optional, bounded provider adapter. Evaluate a pinned local catalog index because the public dataset and the live service can differ. Check the returned title coordinates, segment map and duration where available against the local scan. Keep the fingerprint, candidate edition or pressing, title mapping and confirmed metadata as separate records. Preserve one-to-many release candidates for reused masterings. Use accepted external work or series IDs for optional metadata and artwork enrichment. Volume label, filename, box barcode and local title groups can suggest candidates when disc lookup misses. Gate automatic adoption on evidence from representative collections. Start with automatic suggestions and explicit confirmation. See [metadata authority](decisions/0007-manual-metadata-authority.md) and the [catalog findings](dvd-video-research.md#what-can-be-identified-automatically).

**UI/UX requirements.** Show the proposed work, edition and disc number above a review table of local titles and suggested labels. Let the curator confirm consistent rows together, reorder episodes, label extras, distinguish a play-all from individual episodes, and preview exceptions in place. Show whether the catalog had no match, returned conflicting matches or could not be reached. The same form should allow a minimal manual label, with optional fields available when needed. Display accepted artwork and names in disc detail, browse and search. Preserve manual corrections when suggestions refresh.

**Acceptance.** Use fixed examples for a known pressing, a reused pressing across packages, a multi-disc season, an unmatched disc and a stale or inconsistent provider mapping. Verify that a curator can correct the episode order, that a concurrent refresh cannot replace those corrections, and that accepted labels and artwork survive reindex. Measure pressing hits and correct title mappings separately on an independently labeled sample. Provider availability must not determine the automated test outcome.

## 4. Prepare and watch offline

**Goal and feature.** A user can select a film or several confirmed episodes, choose a device-compatible profile, and download finished copies. Each copy plays on the supported client after disconnecting, with the requested chapters, audio and subtitle treatment.

**Architecture proposal.** Reuse the title resolver and durable Jobs. Freeze the source identity, title or chapter coordinates, angle, selected tracks, profile and tool version at admission. Validate source bytes in background preparation. Publish each completed derivative with its provenance through the existing archive writer. Converge equivalent preparation requests where possible. Treat durable server preparation and the client download as separate lifecycles. Verify the completed download before exposing it offline. Evaluate H.264/AAC MP4 with chapters for the first client. Qualify a clear policy for DVD bitmap subtitles, such as a selected forced or full track burned into that profile. Offer selectable audio or subtitles only for profiles and clients that can play the included tracks. See [durable workflow ownership](decisions/0012-durable-workflow-ownership-and-fencing.md) and the [subtitle and output findings](dvd-video-research.md#watching-a-title-without-a-dvd-player).

**UI/UX requirements.** Show the selection and effective audio and subtitle behavior before starting. Offer a batch action for confirmed episodes and show per-title progress, failures and retries. Distinguish **Ready to download** from **Available offline**. Show stored size and let the user remove a local copy. Display title, episode and artwork offline. Offer an opt-in rule to prepare confirmed titles with saved preferences once the batch path is qualified. Leave titles with unresolved choices visible for review.

**Acceptance.** Prepare and download at least one film and an episode batch with a forced subtitle case. Interrupt a job and a download, verify their resulting states, and retry without duplicating successful outputs. Disconnect the client from the server and play and seek in a completed file. Confirm that selecting a different track produces the expected variant and that removing the local copy leaves the server derivative and original available.

## 5. Play the original menus

**Goal and feature.** A viewer can open the archived disc in the browser, navigate the original menu with keyboard, pointer or touch, choose a chapter or extra, and return to the menu as authored. The title list stays available for discs or paths outside supported menu coverage.

**Architecture proposal.** Compare a native libdvdnav worker against the webdvd WebAssembly approach using the same authored fixtures and a native reference player. Prefer the implementation that follows the actual navigation stream through first play, stills, loops, title jumps and post-title commands. Keep one VM per viewing session, with bounded read-only access to the chosen archive. Route commands and media through the authorized session. Use a generation for each transition so stale highlights, button presses and media cannot affect a later menu. Measure a low-buffer stream before choosing a transport. Assess headless LibVLC as a comparison for menu rendering and navigation. Keep the worker behind the existing authorization and exposure boundaries. Any direct media path must satisfy the separate isolation contract. See [menu research](dvd-video-research.md#watching-the-disc-as-a-disc), [exposure and authorization](decisions/0009-exposure-composition-and-independent-authorization.md), and [direct media isolation](decisions/0015-isolated-direct-media-delivery.md).

**UI/UX requirements.** Place **Play disc** beside **Play title** on the disc detail. Start with the disc's authored first play. Provide directional controls, Activate, and a Menu action with visible focus and selection. Keep button hit areas and highlights aligned in letterboxed, widescreen and full-screen playback. Handle still menus, loading, session expiry and unsupported navigation visibly. Let the viewer return to the title list from the player and start a new disc session after an interruption.

**Acceptance.** Compare a synthetic disc with known transitions and representative commercial discs against the native reference player. Exercise first play, animated and still menus, chapter and extra selection, post-title returns, audio or subtitle menu changes, and independent navigation by two viewers. Record start and button-to-picture latency, A/V sync and session resource cost on the intended host. Agree on the supported menu behavior and latency budget before qualifying the milestone. Verify that closing or revoking a session stops its worker and invalidates commands and media access.

## Decisions for the architecture discussion

| When | Choice to settle | Evidence to bring |
| --- | --- | --- |
| Before 1 | First supported archive forms, treatment of CSS and linkage of playable copies | Capture inventory and recovery logs from an unencrypted disc, a damaged disc and a CSS disc. Separate capture completeness from playback coverage. |
| Before 2 | Extraction backend, deployment build and initial track/angle coverage | The packaged tool's output on an episodic disc with overlapping titles, commentary and forced bitmaps, and a film with a known chapter map. |
| Before 3 | Live, local or hybrid catalog lookup, and whether any mapping can be adopted automatically | Match and mapping accuracy on representative titles, including multiple editions and API misses. Review provider terms before using live data in a shipped workflow. |
| Before 4 | First offline client and its supported audio/subtitle profile | A completed download played with the network disabled, including forced subtitles and seeking. |
| Before 5 | VM placement, media/control transport and supported authored behavior | Comparison of native and WASM approaches on the same discs, with measured interaction latency and session cost. |
