//! Shared resource bounds for catalog, provider, metadata, and presentation payloads.
//!
//! All stages in the metadata and catalog pipeline (provider acquisition,
//! snapshot parsing, candidate observations, provisional imports, and module
//! presentation) reference these constants so changing a bound applies
//! consistently end-to-end.

/// Maximum serialized size of a single parsed catalog entry (e.g., one
/// MusicBrainz/Discogs release observation or DAT game entry).
pub const MAX_CATALOG_ENTRY_BYTES: usize = 512 * 1024;

/// Maximum combined serialized size of all entries in one parsed catalog snapshot.
pub const MAX_CATALOG_INDEX_BYTES: usize = 64 * 1024 * 1024;

/// Maximum serialized size of a parsed snapshot observation header.
pub const MAX_PARSED_OBSERVATION_BYTES: usize = 1024 * 1024;

/// Maximum serialized size of a single metadata or import candidate observation.
/// Derived from [`MAX_CATALOG_ENTRY_BYTES`] so any valid parsed catalog entry
/// can flow into candidate storage without hitting a tighter downstream cap.
pub const MAX_METADATA_CANDIDATE_OBSERVATION_BYTES: usize = MAX_CATALOG_ENTRY_BYTES;

/// Maximum serialized size of a single structured value in a module presentation.
/// Derived from [`MAX_CATALOG_ENTRY_BYTES`] so presentation values built from a
/// valid candidate observation cannot exceed the presentation bound.
pub const MAX_PRESENTATION_VALUE_BYTES: usize = MAX_CATALOG_ENTRY_BYTES;

/// Maximum serialized size of a metadata refresh raw observation bundle.
pub const MAX_METADATA_REFRESH_BYTES: usize = 8 * 1024 * 1024;

/// Maximum response body size for JSON metadata providers (MusicBrainz, etc.).
pub const MAX_PROVIDER_JSON_BYTES: u64 = 8 * 1024 * 1024;

/// Maximum response body size for Discogs JSON responses.
pub const MAX_DISCOGS_JSON_BYTES: u64 = 4 * 1024 * 1024;

/// Maximum response body size for cover art images.
pub const MAX_PROVIDER_IMAGE_BYTES: u64 = 20 * 1024 * 1024;

/// Prefix for provider errors caused by a rejected API key or token.
/// Shared across providers and queue workers so rejected credentials
/// immediately pause queued batch work.
pub const PROVIDER_AUTH_REJECTED_PREFIX: &str = "API key rejected: ";

pub fn provider_auth_rejected(detail: impl std::fmt::Display) -> crate::Error {
    crate::Error::Unavailable(format!("{PROVIDER_AUTH_REJECTED_PREFIX}{detail}"))
}

pub fn is_provider_auth_rejected(message: &str) -> bool {
    message.starts_with(PROVIDER_AUTH_REJECTED_PREFIX)
}
