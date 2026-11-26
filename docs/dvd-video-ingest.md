# DVD archives in Video collections

Create a **Video** collection under **Administration → Create collection**.
Under **Imports**, select that collection and choose folders or files from the
browser, or packages from a configured server inbox. The same review works for
one package or a batch. **Add or import** also offers guided import for an
individual source. A disk or mounted share on the server must be configured as
an inbox; Collector does not read an optical drive directly. See the
[capture recipe and tradeoffs](dvd-video-research.md#getting-an-archive).

| Supplied files | Package boundary |
| --- | --- |
| One ISO | The image and recognized same-stem capture files in the same directory |
| DVD folder | The DVD root with one `VIDEO_TS/VIDEO_TS.IFO`; files submitted under that root, including extras, are retained |
| `VIDEO_TS` directory alone | The supplied directory; files outside it are outside the archive |
| Unrecognized or ambiguous files | Review unassigned files in batch discovery; submit an explicit package with **Save originals only** if inspection is not applicable |

Review files and destination before starting. Leave archives unattached to
preserve first, or attach them to an existing entry. Collector must not infer
titles, physical ownership, or an edition from filenames or DVD control
tables. In a batch, each package has its own transfer, original and processing
state. Browser uploads resume from their retained offsets after the original
files are reselected. Accepted inbox work continues on the server. The
staging job must verify that the copied bytes match the reviewed source
files before publication. Loose ISOs and their sidecars use the reviewed file
selection, including on restart. Sidecars with overlapping names follow the
longest matching ISO stem in their directory. Inbox cleanup is available for
other collection types with dedicated package directories.

Open **DVD archives** from the Video collection's Imports page. The archive
detail provides original downloads, file sharing status, inspection and
association. An unattached archive belongs to its collection and remains
accessible there. To assign it to a physical disc, add the physical inventory
on the entry, then select its disc under **Entry and supplied-copy link**.

Capture logs, read maps, checksum lists, and files with key or CSS extensions
default to **Curators only**. Keep diagnostic or key material private. Original
digests describe the bytes Collector retained. The current reader interprets
bounded GNU ddrescue map tables with contiguous ranges starting at byte zero.
It distinguishes bytes the map reports as finished, unreadable or unresolved.
An image-sized map describes its reported extent; it does not verify the image
or prove that every sector could be read. Other reports remain downloadable
as supplied. Include tool, drive, date or other capture notes in a sidecar
when you want to preserve that information with the archive.

**Inspect DVD structure** runs after preservation unless skipped. It can also
be requested from a saved archive. The worker checks preserved inputs, then
uses `lsdvd` with libdvdread to report declared titles, title set and chapter
coordinates, angles, audio and subtitle tracks, and languages when declared.
Container images include the reader; for a native install, make `lsdvd`
available on the server's PATH. Inspection needs temporary space on the server
state volume for the image or the DVD folder's control files. The reader may
omit titles whose control files it cannot read. A missing tool, unreadable control
structure or cancelled inspection does not undo a successful original save.
Inspection and capture-map details are available to curators. The results do
not establish playable MPEG streams, functional menus, protection status,
catalog identity, or release metadata.

To link a separately supplied whole-disc copy, import it independently and
open its archive. Under **Entry and supplied-copy link**, choose the saved
original and how the copy was obtained. The link records the curator's claim
and can be changed or cleared without deleting either source. Collector
compares the declared layouts when both inspections are available; agreement
does not establish byte equivalence or playback. Each copy retains its own
files, reports and inspection. The relation neither grants access nor selects
a source for playback.

The Video collection type can also preserve explicit packages for other
formats. [Watch video](dvd-video-playback.md) covers DVD title playback and
compatible stored files. Video preparation, automatic identification and
Blu-ray interpretation are later work. See the
[research](dvd-video-research.md) and [milestone proposals](dvd-video-milestones.md).
