# Web design

A quiet archival catalog with an olive paper sidebar and compact artwork/text rows. The collection itself is the main visual content; no dashboard hero or fabricated statistics.

Tokens: paper #f7f6f0, ink #26362e, secondary #6d766e, forest #295744, rule #dcdfd5, selected paper #d9e6bb. Avenir Next/system sans handles dense inventory; Iowan Old Style/Palatino gives collection headings an editorial tone. Layout is left aligned: collection rail and searchable rows. There is no detail pane: an album row expands in place to its tracks, and Open leads to the entry's page. On narrow screens the rail becomes a horizontal selector and a row's actions wrap under its title.

Cover art is always adjacent to textual entries; reserved image space avoids layout shifts. Missing covers have a consistent marked placeholder. Tentative identity gets a separate textual status, never an artwork error icon. Navigation and primary actions have visible keyboard focus. No motion is required. Management entrypoints are separate bundles mounted only on permitted listeners.

Problems are shown in the server's words. Each review reason arrives with its
level, a short label, a plain sentence and its ways out; screens show those as
given and never keep their own table of reason names, levels or fixes. A
reason's level sets its mark (blocked, decision, polish, setup), and a way out
is a button only when it does what its label says.

Repeated list and table rows should use alternating backgrounds by default.
Use the shared `--row-stripe` token or the `striped-rows` class. Section headings
and pagination controls do not count as data rows. Keep corresponding fields
and controls aligned in columns, with a contained horizontal scroll area when
the columns need more room.
