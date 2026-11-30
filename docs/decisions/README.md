# Architecture decisions

These are proposed decisions that the owner has not yet reviewed. Don't treat
them as requirements or cite them as the reason for a restriction; check with
the owner when one matters.

| Decision | Summary |
| --- | --- |
| [0001](0001-application-policy-and-mechanism-boundaries.md) | Application policy and mechanism boundaries |
| [0002](0002-independent-collection-identities.md) | Collection entity model and independent identities |
| [0003](0003-portable-and-private-authority.md) | Portable collection data vs. private operational state |
| [0004](0004-single-writer-publication-and-recovery.md) | Single-writer publication and recovery |
| [0005](0005-lossless-module-data-and-write-eligibility.md) | Lossless module data and write eligibility |
| [0006](0006-source-bound-evidence-and-coverage.md) | Source-bound evidence and coverage |
| [0007](0007-manual-metadata-authority.md) | Manual metadata authority |
| [0008](0008-meaningful-provenance-and-bounded-lookup-history.md) | Meaningful provenance, bounded lookup history |
| [0009](0009-exposure-composition-and-independent-authorization.md) | Exposure by router composition, independent authorization |
| [0010](0010-trust-before-credentials-and-native-enrollment.md) | Trust before credentials; native enrollment |
| [0011](0011-input-bound-command-receipts.md) | Input-bound command receipts |
| [0012](0012-durable-workflow-ownership-and-fencing.md) | Durable workflow ownership and fencing |
| [0013](0013-bounded-projections-and-client-refresh-state.md) | Bounded projections; clients own refresh state |
| [0014](0014-playback-delivery-separate-from-integrity.md) | Playback separate from integrity verification |
| [0015](0015-isolated-direct-media-delivery.md) | Isolated direct media delivery |
| [0016](0016-coordinated-pre-release-evolution.md) | Pre-release evolution with data preservation |
| [Security](security.md) | Trust boundaries, recovery and enrollment rules |
| [Home-lab scope](home-lab-scope.md) | Product scope, provenance, security and backup expectations |
| [CD capture](cd-audio-capture-tradeoff.md) | Accepting Q-subchannel errors on ordinary music CDs |
| [Import to library flow](import-to-library-flow.md) | One review queue, and the same fixes for an entry on Review and its entry page, from import to finished entry (mostly implemented) |

To add a decision, create the next numbered file with Context, Decision and
(optionally) Consequences sections, and add it to this table.
