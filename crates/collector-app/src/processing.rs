use chrono::{DateTime, Utc};
use collector_core::{
    ByteLength, CollectionBinding, CollectionId, Digest, ImportId, ImportSourceRebinding,
    MAX_CATALOG_ENTRY_BYTES, MAX_CATALOG_INDEX_BYTES, MAX_PARSED_OBSERVATION_BYTES,
    MAX_PROVIDER_IMAGE_BYTES, ModuleId, ObservationId, OperationId, PackageFileId,
    PackageInventory, PackageScope, ProcessingObservation, RawJson, RecipeId, SnapshotId,
    SourceFingerprint,
};
use serde::{Deserialize, Serialize};

use collector_core::Result;

const MAX_PROVIDER_LIMITATIONS: usize = 128;
const MAX_PROVIDER_LIMITATION_BYTES: usize = 4096;

fn legacy_unassigned_binding() -> CollectionBinding {
    CollectionBinding::LegacyUnassigned
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessingQuery {
    pub collection_id: CollectionId,
    pub source: PackageScope,
    pub source_fingerprint: SourceFingerprint,
    pub operation: Option<OperationId>,
    pub after: Option<ObservationId>,
    pub limit: u16,
}

impl ProcessingQuery {
    pub fn validate(&self) -> Result<()> {
        if !(1..=200).contains(&self.limit) {
            return Err(collector_core::Error::Invalid(
                "processing page limit must be 1..=200".into(),
            ));
        }
        self.source_fingerprint.validate()?;
        if self.source_fingerprint.source != self.source {
            return Err(collector_core::Error::Invalid(
                "processing query source does not match its fingerprint".into(),
            ));
        }
        Ok(())
    }
}

/// Identities and inputs for one processing attempt, fixed before execution.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrozenProcessingJob {
    pub collection_id: CollectionId,
    #[serde(default = "legacy_unassigned_binding")]
    pub collection_binding: CollectionBinding,
    pub operation: OperationId,
    pub operation_version: u32,
    pub source: PackageScope,
    pub source_fingerprint: SourceFingerprint,
    pub snapshot_id: Option<SnapshotId>,
    pub observation_id: ObservationId,
    pub selection: RawJson,
    pub created_at: DateTime<Utc>,
}

impl FrozenProcessingJob {
    pub fn validate(&self) -> Result<()> {
        self.collection_binding.validate()?;
        if !matches!(self.collection_binding, CollectionBinding::Assigned { .. }) {
            return Err(collector_core::Error::Invalid(
                "processing jobs require an assigned collection owner".into(),
            ));
        }
        if self.operation_version == 0 {
            return Err(collector_core::Error::Invalid(
                "processing operation version must be non-zero".into(),
            ));
        }
        self.source_fingerprint.validate()?;
        if self.source_fingerprint.source != self.source {
            return Err(collector_core::Error::Invalid(
                "frozen job source does not match its fingerprint".into(),
            ));
        }
        if self.selection.get().len() > 64 * 1024 {
            return Err(collector_core::Error::Invalid(
                "processing selection is oversized".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SnapshotQuery {
    pub collection_id: CollectionId,
    pub snapshot_id: SnapshotId,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SnapshotRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acquisition_key: Option<String>,
    pub id: SnapshotId,
    pub collection_id: CollectionId,
    pub provider: ModuleId,
    pub media_type: String,
    pub bytes: ByteLength,
    pub digest: Digest,
    #[schema(value_type = Object)]
    pub parsed_observation: RawJson,
    pub created_at: DateTime<Utc>,
}

impl SnapshotRecord {
    /// Validate metadata before publishing; the writer separately hashes the
    /// streamed bytes and compares them with this digest and length.
    pub fn validate(&self) -> Result<()> {
        self.provider.validate()?;
        self.digest.validate()?;
        if self.digest.algorithm != collector_core::HashAlgorithm::Sha256
            || self.media_type.is_empty()
            || self.media_type.len() > 255
            || self.media_type.chars().any(char::is_control)
            || self.bytes.0 > 512 * 1024 * 1024
            || self.parsed_observation.get().len() > MAX_PARSED_OBSERVATION_BYTES
        {
            return Err(collector_core::Error::Invalid(
                "invalid snapshot metadata".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderRequest {
    pub collection_id: CollectionId,
    pub provider: ModuleId,
    pub operation: OperationId,
    pub source_fingerprint: Option<SourceFingerprint>,
    pub query: RawJson,
    pub maximum_response_bytes: u64,
}

impl ProviderRequest {
    pub fn validate(&self) -> Result<()> {
        self.provider.validate()?;
        if self.maximum_response_bytes == 0
            || self.maximum_response_bytes > 512 * 1024 * 1024
            || self.query.get().len() > 64 * 1024
        {
            return Err(collector_core::Error::Invalid(
                "provider request is invalid or oversized".into(),
            ));
        }
        if let Some(fingerprint) = &self.source_fingerprint {
            fingerprint.validate()?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderResponse {
    pub media_type: String,
    pub bytes: Vec<u8>,
    pub digest: Digest,
    pub parsed_observation: RawJson,
    pub limitations: Vec<String>,
}

impl ProviderResponse {
    pub fn validate(&self, maximum_response_bytes: u64) -> Result<()> {
        if maximum_response_bytes == 0
            || maximum_response_bytes > MAX_PROVIDER_IMAGE_BYTES
            || self.media_type.is_empty()
            || self.media_type.len() > 255
            || self.media_type.chars().any(char::is_control)
            || self.bytes.len() as u64 > maximum_response_bytes
            || self.parsed_observation.get().len() > MAX_PARSED_OBSERVATION_BYTES
            || self.limitations.len() > MAX_PROVIDER_LIMITATIONS
            || self.limitations.iter().any(|limitation| {
                limitation.len() > MAX_PROVIDER_LIMITATION_BYTES
                    || limitation.chars().any(char::is_control)
            })
        {
            return Err(collector_core::Error::Invalid(
                "provider response is invalid or oversized".into(),
            ));
        }
        self.digest.validate()?;
        if self.digest != Digest::sha256(&self.bytes) {
            return Err(collector_core::Error::Invalid(
                "provider response digest mismatch".into(),
            ));
        }
        Ok(())
    }
}

pub trait ProcessingReadPort: Send + Sync {
    fn grouped_observations(
        &self,
        query: &ProcessingQuery,
    ) -> Result<collector_core::Page<crate::ProcessingResultGroup>>;
    fn scan_result(&self, key: &str) -> Result<Option<crate::ProcessingResultGroup>>;
    fn observations(
        &self,
        query: &ProcessingQuery,
    ) -> Result<collector_core::Page<collector_core::ProcessingObservation>>;
}

pub trait SnapshotPort: Send + Sync {
    fn snapshot(&self, query: SnapshotQuery) -> Result<SnapshotRecord>;
    /// Streams bytes so large DAT snapshots are never buffered.
    fn snapshot_bytes(&self, query: SnapshotQuery) -> Result<Box<dyn std::io::Read + Send>>;
    fn snapshots(
        &self,
        collection_id: CollectionId,
        after: Option<SnapshotId>,
        limit: u16,
    ) -> Result<collector_core::Page<SnapshotRecord>>;
    fn active_game_snapshots(&self, collection_id: CollectionId) -> Result<Vec<SnapshotId>>;
    fn active_snapshot(
        &self,
        collection_id: CollectionId,
        provider: &ModuleId,
    ) -> Result<Option<SnapshotId>>;
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CatalogSnapshotStatus {
    pub identification_job_id: Option<collector_core::JobId>,
    pub inactive_reason: Option<String>,
    pub snapshot: SnapshotRecord,
    pub active: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportCatalogSnapshotCommand {
    pub collection_id: CollectionId,
    pub provider: ModuleId,
    pub source: String,
}

impl ImportCatalogSnapshotCommand {
    pub fn validate(&self) -> Result<()> {
        self.provider.validate()?;
        if self.source.is_empty()
            || self.source.len() > 120
            || !self
                .source
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        {
            return Err(collector_core::Error::Invalid(
                "invalid configured catalog source".into(),
            ));
        }
        Ok(())
    }
}

/// Browser uploads use the same provider and immutable snapshot pipeline as local DATs.
pub const MAX_DAT_UPLOAD_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema, utoipa::IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub struct DatUploadMetadata {
    pub system: String,
    pub catalog: String,
    pub byte_domain: String,
}
impl DatUploadMetadata {
    pub fn validate(&self) -> Result<()> {
        for (value, maximum) in [(&self.system, 120), (&self.catalog, 255)] {
            if value.trim().is_empty()
                || value.len() > maximum
                || value.chars().any(char::is_control)
            {
                return Err(collector_core::Error::Invalid(
                    "Enter a platform and catalog name (up to 120 and 255 bytes).".into(),
                ));
            }
        }
        if !matches!(
            self.byte_domain.as_str(),
            "org.junk.game.raw-bytes"
                | "org.junk.game.nes.ines-payload"
                | "org.junk.game.n64.z64-big-endian"
                | "org.junk.game.snes.headerless-payload"
                | "org.junk.game.pce.hucard-payload"
                | "org.junk.game.cd.raw-2352-track"
        ) {
            return Err(collector_core::Error::Invalid(
                "Choose a supported catalog byte variant.".into(),
            ));
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UploadedDatCatalog {
    pub metadata: DatUploadMetadata,
    pub digest: Digest,
    pub bytes: ByteLength,
}
impl UploadedDatCatalog {
    pub fn validate(&self) -> Result<()> {
        self.metadata.validate()?;
        self.digest.validate()?;
        if self.digest.algorithm != collector_core::HashAlgorithm::Sha256
            || self.bytes.0 == 0
            || self.bytes.0 > MAX_DAT_UPLOAD_BYTES as u64
        {
            return Err(collector_core::Error::Invalid(
                "Upload an extracted DAT file between 1 byte and 64 MiB.".into(),
            ));
        }
        Ok(())
    }
}
/// Private immutable upload staging; no adapter paths cross this boundary.
pub trait UploadedCatalogPort: Send + Sync {
    fn stage_uploaded_catalog(&self, bytes: &[u8]) -> Result<Digest>;
    fn uploaded_catalog(&self, upload: &UploadedDatCatalog) -> Result<Box<dyn crate::MediaReader>>;
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ActivateCatalogSnapshotCommand {
    pub snapshot_id: SnapshotId,
}

/// Buffered provider responses. Artwork and large catalogs use StreamingProviderPort.
pub trait ProviderPort: Send + Sync {
    fn acquire(
        &self,
        request: &ProviderRequest,
        execution: &mut dyn ProcessingExecutionContext,
    ) -> Result<ProviderResponse>;
}

pub trait ProcessingExecutionContext {
    fn frozen_job(&self) -> &FrozenJobInput;
    fn report_progress(
        &mut self,
        phase: &str,
        completed_units: u64,
        total_units: u64,
    ) -> Result<()>;
    fn cancellation_requested(&self) -> Result<bool>;
}

/// Acquisition has frozen query/output identity but need not have a file source.
/// The executor checkpoints the actual response before processing it or retrying.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrozenAcquisitionJob {
    pub request: ProviderRequest,
    #[serde(default = "legacy_unassigned_binding")]
    pub collection_binding: CollectionBinding,
    /// Item-scoped enrichment binds authorization and later observation mapping
    /// without changing collection-scoped snapshot ownership.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<collector_core::ItemId>,
    pub snapshot_id: SnapshotId,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", content = "input", rename_all = "snake_case")]
pub enum FrozenJobInput {
    Processing(FrozenProcessingJob),
    AccurateRip(crate::FrozenAccurateRipCheck),
    GameIdentification(crate::FrozenGameIdentification),
    GameCatalogScan(crate::FrozenGameCatalogScan),
    Acquisition(FrozenAcquisitionJob),
    Derivative(crate::FrozenDerivativeJob),
    DerivativeBatch(crate::FrozenDerivativeBatchJob),
    MetadataResolution(crate::FrozenMetadataResolution),
    DigitalMatching(crate::FrozenDigitalMatching),
    ExistingMetadata(crate::FrozenExistingMetadata),
}
impl FrozenJobInput {
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Processing(job) => job.validate(),
            Self::AccurateRip(job) => job.validate(),
            Self::GameIdentification(job) => job.validate(),
            Self::GameCatalogScan(job) => job.validate(),
            Self::MetadataResolution(job) => job.validate(),
            Self::DigitalMatching(job) => job.validate(),
            Self::ExistingMetadata(job) => job.validate(),
            Self::Derivative(job) => job.validate(),
            Self::DerivativeBatch(job) => job.validate(),
            Self::Acquisition(job) => {
                job.collection_binding.validate()?;
                if !matches!(job.collection_binding, CollectionBinding::Assigned { .. }) {
                    return Err(collector_core::Error::Invalid(
                        "acquisition jobs require an assigned collection owner".into(),
                    ));
                }
                job.request.validate()
            }
        }
    }
}

/// Bounded reader; the snapshot writer hashes and re-checks the limit itself.
pub struct ProviderStreamResponse {
    pub media_type: String,
    pub bytes: ByteLength,
    pub digest: Digest,
    pub parsed_observation: RawJson,
    pub reader: Box<dyn std::io::Read + Send>,
}

pub trait StreamingProviderPort: Send + Sync {
    fn acquire_stream(
        &self,
        request: &ProviderRequest,
        execution: &mut dyn ProcessingExecutionContext,
    ) -> Result<ProviderStreamResponse>;
}

/// Adapt a bounded response into the acquisition pipeline.
pub struct BoundedProviderAdapter(pub std::sync::Arc<dyn ProviderPort>);

impl StreamingProviderPort for BoundedProviderAdapter {
    fn acquire_stream(
        &self,
        request: &ProviderRequest,
        execution: &mut dyn ProcessingExecutionContext,
    ) -> Result<ProviderStreamResponse> {
        let response = self.0.acquire(request, execution)?;
        response.validate(request.maximum_response_bytes)?;
        Ok(ProviderStreamResponse {
            media_type: response.media_type,
            bytes: ByteLength(response.bytes.len() as u64),
            digest: response.digest,
            parsed_observation: response.parsed_observation,
            reader: Box::new(std::io::Cursor::new(response.bytes)),
        })
    }
}

#[derive(Clone, Debug)]
pub struct ParsedCatalogSnapshot {
    pub observation: RawJson,
    pub entries: Vec<RawJson>,
}

impl ParsedCatalogSnapshot {
    pub fn validate(&self) -> Result<()> {
        if self.observation.get().len() > MAX_PARSED_OBSERVATION_BYTES
            || self.entries.len() > 1_000_000
        {
            return Err(collector_core::Error::Invalid(
                "parsed catalog snapshot is invalid or oversized".into(),
            ));
        }
        let mut bytes = 0_usize;
        for entry in &self.entries {
            bytes = bytes.saturating_add(entry.get().len());
            if entry.get().len() > MAX_CATALOG_ENTRY_BYTES || bytes > MAX_CATALOG_INDEX_BYTES {
                return Err(collector_core::Error::Invalid(
                    "parsed catalog index exceeds its resource bound".into(),
                ));
            }
        }
        Ok(())
    }
}

/// Rebuildable parser/index adapter for exact archived provider bytes. The
/// returned rows are neutral raw observations; module policy interprets them.
pub trait CatalogParserPort: Send + Sync {
    fn parse_snapshot(
        &self,
        record: &SnapshotRecord,
        reader: &mut dyn std::io::Read,
        cancelled: &mut dyn FnMut() -> Result<bool>,
    ) -> Result<ParsedCatalogSnapshot>;
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableProcessingRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inputs: Option<crate::ScanIdentity>,
    pub observation: ProcessingObservation,
    pub import_rebinding: Option<ImportSourceRebinding>,
}

impl PortableProcessingRecord {
    pub fn validate(&self) -> Result<()> {
        self.observation.validate()?;
        if let Some(inputs) = &self.inputs {
            inputs.validate()?;
            if inputs.collection_id != self.observation.collection_id
                || inputs.operation != self.observation.operation
                || inputs.operation_version != self.observation.operation_version
                || inputs.source != self.observation.source_fingerprint
            {
                return Err(collector_core::Error::Invalid(
                    "Scan inputs differ from the recorded computation".into(),
                ));
            }
        }

        if !matches!(
            self.observation.source_fingerprint.source,
            PackageScope::Representation(_)
        ) {
            return Err(collector_core::Error::Invalid(
                "portable observations require a Representation source".into(),
            ));
        }
        if let Some(rebinding) = &self.import_rebinding {
            rebinding.validate()?;
            if self.observation.source_fingerprint != rebinding.committed_fingerprint {
                return Err(collector_core::Error::Invalid(
                    "observation does not use its committed Representation fingerprint".into(),
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProcessingSummary {
    pub last_checked_at: DateTime<Utc>,
    pub occurrences: u64,
    pub observation_id: ObservationId,
    pub operation: OperationId,
    pub source: PackageScope,
    pub snapshot_id: Option<SnapshotId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<Object>)]
    pub snapshot_observation: Option<RawJson>,
    #[schema(value_type = Object)]
    pub result: RawJson,
    pub current: bool,
    pub support: collector_core::OperationSupport,
    pub limitations: Vec<String>,
    pub legacy_provenance: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StartProcessingCommand {
    pub operation: OperationId,
    pub operation_version: u32,
    pub representation_id: collector_core::RepresentationId,
    pub snapshot_id: Option<SnapshotId>,
    #[schema(value_type = Object)]
    pub selection: RawJson,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AcquireAccurateRipCommand {
    pub representation_id: collector_core::RepresentationId,
    pub structure_observation_id: ObservationId,
}

/// Inventory fields against which this authority revision was resolved.
/// Whether a music entry's saved originals came from a physical disc image or
/// from a collection of audio files. Absent when neither or both are present,
/// or for non-music entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportedMusicSource {
    PhysicalDisc,
    DigitalFiles,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetadataInventoryState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<collector_core::ModuleData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub music_source: Option<ImportedMusicSource>,
    pub revision: collector_core::Revision,
    pub title: String,
    pub subtitle: String,
}

impl From<&collector_core::Item> for MetadataInventoryState {
    fn from(item: &collector_core::Item) -> Self {
        Self {
            domain: Some(item.domain.clone()),
            music_source: crate::metadata::imported_music_source(item),
            revision: item.revision,
            title: item.title.clone(),
            subtitle: item.subtitle.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetadataAuthorityRecord {
    /// Decision algorithm version; older records keep the one they used.
    #[serde(default = "legacy_metadata_policy")]
    pub resolution_policy: u32,
    /// Current versions used for automatic resolution; history remains selectable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_candidates: Option<Vec<collector_core::MetadataCandidateIdentity>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inventory: Option<MetadataInventoryState>,
    pub collection_id: CollectionId,
    pub item_id: collector_core::ItemId,
    pub revision: collector_core::Revision,
    pub authority: collector_core::MetadataAuthority,
    /// A refresh appends observations in the same durable revision that records
    /// the resulting display. Authority-only changes leave this empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub observations: Vec<collector_core::MetadataRefreshObservation>,
    /// Absent on older records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<collector_core::ResolvedMetadataDisplay>,
    pub updated_at: DateTime<Utc>,
}

fn legacy_metadata_policy() -> u32 {
    1
}

/// The decision algorithm new metadata records use. A change to how displays
/// are resolved needs a new version: records keep the one they were saved
/// with, and startup checks each display against its own version.
/// 5: a match without a cover may use another release of the same album's.
/// 6: disambiguate physical CD vs digital-only MusicBrainz albums using the
/// imported source kind (disc image vs collection of files).
pub const METADATA_RESOLUTION_POLICY: u32 = 6;

impl MetadataAuthorityRecord {
    /// Check the materialized projection against its frozen inventory inputs and
    /// the candidate history available at this revision, including during reindex.
    pub fn validate_display(
        &self,
        candidates: &[collector_core::MetadataCandidateObservation],
    ) -> Result<()> {
        if let Some(inventory) = &self.inventory {
            let current = crate::metadata::current_metadata_candidates(
                &self.authority,
                candidates,
                self.current_candidates.as_deref(),
            )?;
            let mut expected = crate::metadata::resolve_metadata_fields_with_policy(
                &inventory.title,
                &inventory.subtitle,
                &self.authority,
                &current,
                self.authority
                    .automatic_language
                    .as_ref()
                    .map_or("en", collector_core::LanguageTag::as_str),
                inventory.music_source,
                self.resolution_policy,
            )?;
            if self.resolution_policy <= 2 {
                if expected.title.source == collector_core::MetadataValueSource::Provisional {
                    expected.title.source = collector_core::MetadataValueSource::Manual;
                }
                if let Some(subtitle) = &mut expected.subtitle
                    && subtitle.source == collector_core::MetadataValueSource::Provisional
                {
                    subtitle.source = collector_core::MetadataValueSource::Manual;
                }
            } else if let Some(domain) = &inventory.domain {
                crate::metadata::resolve_metadata_domain(
                    domain,
                    &self.authority,
                    &current,
                    &mut expected,
                )?;
            }
            if self.display.as_ref() != Some(&expected) || inventory.revision.0 == 0 {
                return Err(collector_core::Error::Invalid(
                    "metadata display disagrees with its frozen inputs".into(),
                ));
            }
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        if !matches!(self.resolution_policy, 1..=METADATA_RESOLUTION_POLICY) {
            return Err(collector_core::Error::Unavailable(
                "unknown metadata resolution policy".into(),
            ));
        }
        if self.revision.0 == 0 {
            return Err(collector_core::Error::Invalid(
                "metadata authority revision is required".into(),
            ));
        }
        self.authority.validate()?;
        if self.observations.len() > 2 {
            return Err(collector_core::Error::Invalid(
                "a metadata revision contains too many observations".into(),
            ));
        }
        let mut ids = std::collections::BTreeSet::new();
        for observation in &self.observations {
            observation.validate()?;
            if !ids.insert(observation.id) {
                return Err(collector_core::Error::Invalid(
                    "a metadata revision contains a duplicate observation".into(),
                ));
            }
        }
        if let Some(display) = &self.display {
            display.validate()?;
        }
        Ok(())
    }
}

/// Live music metadata entry and a currently authorized curator for maintenance.
pub struct MetadataMaintenanceCandidate {
    pub item_id: collector_core::ItemId,
    pub user_id: collector_core::UserId,
}

/// Persistence and package access; authorization stays in CollectionService.
pub trait ProcessingPort: ProcessingReadPort + SnapshotPort + Send + Sync {
    fn ensure_snapshot_current(
        &self,
        item: collector_core::ItemId,
        snapshot: SnapshotId,
    ) -> Result<()>;
    fn conversion_scratch(&self) -> Result<Box<dyn crate::ConversionScratch>>;
    fn derivative_committed(&self, frozen: &crate::FrozenDerivativeJob) -> Result<bool>;
    fn publish_derivative(
        &self,
        claim: &crate::JobClaim,
        frozen: &crate::FrozenDerivativeJob,
        validation: &crate::ConversionValidation,
        scratch: &mut dyn crate::ConversionScratch,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<()>;
    fn package_inventory(
        &self,
        collection: CollectionId,
        source: PackageScope,
    ) -> Result<PackageInventory>;
    /// Current committed file identities/digests, without reading payload bytes.
    fn recorded_source(
        &self,
        collection: CollectionId,
        source: PackageScope,
    ) -> Result<SourceFingerprint>;
    fn validated_fingerprint_file(
        &self,
        collection: CollectionId,
        source: PackageScope,
        file: &collector_core::PackageFileFingerprint,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Box<dyn crate::MediaReader>>;
    fn fingerprint_cache(&self, key: &str) -> Result<Option<RawJson>>;
    fn cache_fingerprint(&self, key: &str, value: &RawJson) -> Result<()>;
    fn package_file(
        &self,
        collection: CollectionId,
        source: PackageScope,
        file: PackageFileId,
    ) -> Result<Box<dyn crate::MediaReader>>;
    fn save_provisional_observation(
        &self,
        import: ImportId,
        job: collector_core::JobId,
        record: &ProcessingObservation,
    ) -> Result<()>;
    fn provisional_observations(&self, import: ImportId) -> Result<Vec<ProcessingObservation>>;
    fn publish_processing_record(
        &self,
        claim: &crate::JobClaim,
        record: PortableProcessingRecord,
    ) -> Result<()>;
    fn publish_snapshot(
        &self,
        claim: &crate::JobClaim,
        record: SnapshotRecord,
        reader: &mut dyn std::io::Read,
        cancelled: &mut dyn FnMut() -> Result<bool>,
    ) -> Result<SnapshotId>;
    fn processing_record(&self, id: ObservationId) -> Result<PortableProcessingRecord>;
    fn recipe(&self, id: RecipeId) -> Result<collector_core::ConversionRecipe>;
    /// Delete the files of saved formats that this capture no longer lists.
    /// Only copies this server made (they have a conversion recipe) are
    /// deleted; originals are never touched. Returns the bytes freed.
    fn discard_unlisted_derivatives(&self, capture: collector_core::CaptureId) -> Result<u64>;
    fn publish_recipe(
        &self,
        job: collector_core::JobId,
        collection: CollectionId,
        recipe: collector_core::ConversionRecipe,
    ) -> Result<()>;
    fn publish_metadata_for_job(
        &self,
        claim: &crate::JobClaim,
        record: MetadataAuthorityRecord,
    ) -> Result<()>;
    fn publish_metadata_authority(
        &self,
        transaction: collector_core::TransactionId,
        record: MetadataAuthorityRecord,
        context: Option<crate::ItemEffectContext>,
    ) -> Result<()>;
    fn metadata_authority(
        &self,
        collection: CollectionId,
        item: collector_core::ItemId,
    ) -> Result<Option<MetadataAuthorityRecord>>;
    fn metadata_refresh_observed(
        &self,
        collection: CollectionId,
        item: collector_core::ItemId,
        observation: collector_core::ObservationId,
    ) -> Result<bool>;
    /// Whether the entry's newest recorded lookup found nothing. Lookups are
    /// kept in their own history; an authority record only carries the
    /// lookup published with it.
    fn last_metadata_refresh_no_match(
        &self,
        collection: CollectionId,
        item: collector_core::ItemId,
    ) -> Result<bool>;
    /// Publish maintenance only while authorized and idle, fenced with job admission.
    fn publish_metadata_maintenance(
        &self,
        user: collector_core::UserId,
        record: MetadataAuthorityRecord,
    ) -> Result<()>;
    /// Bounded keyset scan of live music entries with metadata and a current curator.
    fn metadata_maintenance_candidates(
        &self,
        after: Option<collector_core::ItemId>,
        limit: u16,
    ) -> Result<Vec<MetadataMaintenanceCandidate>>;
    fn metadata_candidates(
        &self,
        collection: CollectionId,
        item: collector_core::ItemId,
    ) -> Result<Vec<collector_core::MetadataCandidateObservation>>;
}
