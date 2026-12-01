mod assets;
mod email_purchases;
mod http_auth;
mod music_stream;
mod rate_limit;
mod routes;
mod runtime;
#[cfg(test)]
mod tests;

pub mod local_playback;
pub mod passkeys;
pub mod remote_media;

pub(crate) use axum::{
    Json, Router,
    body::Body,
    extract::{ConnectInfo, DefaultBodyLimit, FromRequest, Multipart, Path, Query, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
pub(crate) use collector_api_types::{
    ApproveEnrollment, CompleteEnrollment, EnrollmentCompletion, MusicSearchHit, MusicSearchQuery,
    StartEnrollment,
};
pub(crate) use collector_app::{
    AccountUpdate, AccountView, AcquireAccurateRipCommand, AcquireMetadataCommand,
    ActivateCatalogSnapshotCommand, ApplyMetadataSnapshotCommand, AuthenticatedPrincipal,
    CatalogSnapshotStatus, CollectionService, CommandContext, ComponentDetails,
    CorrectIngestAssociationCommand, CorrectLoanCommand, CreateAssetCommand,
    CreateCollectionCommand, CreateImportCommand, DisposeSpecimenCommand, EnrollmentStart,
    EnrollmentView, GrantView, ImportCatalogSnapshotCommand, ImportSourceKind, ImportSourceSummary,
    ImportView, IngestDetail, IngestDiscardResult, IngestPlan, IngestSummary, JobView,
    MediaResource, MetadataArtworkOption, MetadataCareQuery, MetadataPreferences,
    MetadataResolutionView, MetadataReviewView, MusicAlbumCoverage, MusicAlbumPreparationPlan,
    MusicPreparationBatchView, MusicTrackAvailability, NativeDeviceView, PasskeyView,
    PlanIngestCommand, PrepareMusicAlbum, PrepareMusicTrack, PresentedAsset, PresentedCollection,
    PresentedEvidence, PresentedItem, ProcessingSummary, PublishProviderArtworkCommand,
    RecoveryCodesStatus, ResolveMetadataCommand, RetryIngestCommand, ReturnLoanCommand,
    ReviewImportCommand, SaveItemCommand, SaveItemEditCommand, SessionView, SkipIngestStepCommand,
    SpecimenDetails, StartIngestCommand, StartLoanCommand, StartProcessingCommand,
    UndoDisposalCommand, UpdateAssetCommand, UpdateMetadataAuthorityCommand,
    UpdateMetadataPreferences,
};
pub(crate) use collector_app::{
    WorkEntry, WorkHistoryCommand, WorkJobView, WorkJobsQuery, WorkQuery, WorkTarget,
};
pub(crate) use collector_client::Pairing;
pub(crate) use collector_core::*;
pub(crate) use collector_modules::{ModuleDescriptor, Registry};
pub(crate) use collector_store::{Store, Upload, UploadFile};
pub(crate) use email_purchases::*;
pub(crate) use music_stream::{__path_music_stream, music_stream};
pub(crate) use serde::Deserialize;
pub(crate) use std::{
    collections::{HashMap, VecDeque},
    io::{Read, Seek, SeekFrom},
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Instant,
};
pub(crate) use utoipa::openapi::OpenApi;
pub(crate) use utoipa_axum::{
    router::{OpenApiRouter, UtoipaMethodRouterExt},
    routes,
};

pub use crate::http_auth::ApiError;
pub use crate::rate_limit::{RateLimitClock, RateLimits};
pub use crate::routes::admin::{
    BackupReminderFileSetting, EncoderSetting, EncoderState, InboxSetting, ListenerAccess,
    ListenerSetting, ServerFileSettings,
};
pub use crate::routes::auth::{FeaturesResponse, IdentityResponse};
pub use crate::routes::media::parse_range;
pub use crate::routes::{openapi, router};
pub use crate::runtime::{AppState, CatalogSourceView, JobRuntime, start_job_workers};

pub(crate) use crate::assets::*;
pub(crate) use crate::http_auth::*;
pub(crate) use crate::routes::auth::{identity, session_response};
pub(crate) use crate::routes::intake::recover_guided_inbox_staging;
pub(crate) use crate::routes::intake::release_suggested_album_titles;
pub(crate) use crate::routes::media::CancelOnDrop;
pub(crate) use crate::routes::media::{bearer_authentication, file_response};
