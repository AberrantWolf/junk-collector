//! Shared use cases. Every adapter and frontend crosses this authorization boundary.
mod email_purchases;
pub use email_purchases::*;
mod disc_audio;
mod local_playback;
pub use disc_audio::game_audio_search_projection;
mod acoustid_submission;
mod digital_matching;
pub use acoustid_submission::*;
mod digital_pipeline;
pub use digital_matching::*;
pub use digital_pipeline::DigitalMatchingProgress;
mod disc_numbering;
pub mod review_states;
pub use collector_modules::games::extension_system;
pub use collector_modules::music::MusicImportAnalysisOutput;
pub use collector_modules::music::files::FileTrackManifest;
pub use disc_numbering::{DiscSource, disc_sources, discs_unnumbered};
mod file_music;
mod music_export;
mod music_stream;
pub use file_music::{
    UpdateDigitalPurchase, file_music_search_projection, import_preservation_format,
};
pub use music_export::{
    AlbumExportFormat, AlbumZipPlan, CollectionZipPlan, LiveFlacEncodeFn,
    MusicCollectionExportAlbum, MusicCollectionExportCatalog,
};
pub use music_stream::*;
mod documents;
pub use documents::*;
mod backup_reminder;
pub use backup_reminder::*;
mod backup;
pub use backup::*;
mod archive_export;
pub use archive_export::*;
mod game_identification;
pub use game_identification::*;
mod acquisitions;
pub use acquisitions::*;
mod music_credits;
pub use music_credits::*;
mod music_search;
pub use music_search::*;
mod collection_lists;
pub use collection_lists::*;
mod account_access;
pub use account_access::*;
mod collection_management;
pub use collection_management::*;
mod bulk_library;
pub use bulk_library::*;
mod bulk_intake;
pub use bulk_intake::*;
mod album_grouping;
pub use album_grouping::*;
mod automatic_album_grouping;
pub use automatic_album_grouping::AutomaticAlbumGroupCandidate;
mod album_preparation;
pub use album_preparation::*;
mod collection_types;
pub use collection_types::*;
mod derivatives;
mod remote_media;
pub use derivatives::*;
mod guided_ingest;
mod inbox_cleanup;
pub use guided_ingest::{is_inbox_cleanup_directory, is_intake_housekeeping};
pub use inbox_cleanup::*;
mod item_lifecycle;
pub use item_lifecycle::{
    EntryDeletionAccess, ItemPurgeResult, PurgeItemFiles, prepare_clean_reimport,
};
mod cd_checks;
pub use cd_checks::*;
mod library_settings;
pub use library_settings::*;
mod library;
mod library_care;
mod saved_formats;
pub use library::*;
pub use saved_formats::*;
mod metadata_resolution;
pub use library_care::*;
pub use metadata_resolution::*;
mod metadata;
pub use metadata::*;
mod work_history;
pub use work_history::*;
mod scans;
pub use scans::*;
mod processing;
mod processing_cancellation;
pub(crate) use processing_cancellation::ProcessingCancellation;
pub mod security;

pub(crate) use chrono::{DateTime, Utc};
pub(crate) use collector_core::*;
pub(crate) use collector_modules::{
    CapabilityId, CatalogSnapshotInput, DomainEdit, JobSubmission, ModuleDescriptor, ModuleError,
    ModuleHost, ModulePresentation, ModuleResult, OperationEntity, OperationRequest, PackageAccess,
    Registry, RepresentationReader,
};
pub use processing::*;
pub(crate) use serde::de::DeserializeOwned;
pub(crate) use serde::{Deserialize, Serialize};
pub(crate) use std::io::{Read, Seek};
pub(crate) use std::sync::Arc;

/// Module-owned descriptive fields used by the rebuildable browse projection.
/// Unknown schemas keep their generic, authorized browsing behavior.
pub fn browse_sort_fields(item: &Item) -> (String, String) {
    match (item.domain.module.0.as_str(), item.domain.schema_version) {
        ("org.junk.music", 1) => (
            item.domain
                .payload
                .parse::<collector_modules::music::MusicItemData>()
                .ok()
                .and_then(|v| v.artist)
                .unwrap_or_default(),
            String::new(),
        ),
        ("org.junk.games", 1) => (
            String::new(),
            item.domain
                .payload
                .parse::<collector_modules::games::GameItemData>()
                .ok()
                .and_then(|v| v.platform)
                .unwrap_or_default(),
        ),
        _ => (String::new(), String::new()),
    }
}

mod job_dispatch;
mod ports;
mod service_assets_jobs;
mod service_auth;
mod service_items;
mod service_types;

pub use ports::*;
pub(crate) use service_auth::*;
pub use service_types::*;
