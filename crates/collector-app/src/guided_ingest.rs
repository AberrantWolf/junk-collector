use super::*;
use std::collections::{BTreeMap, BTreeSet};

const ANALYSIS_ADMISSION_LIMITATION: &str = "Automatic analysis unavailable: ";

pub(super) fn set_import_analysis_files(
    selection: &mut serde_json::Value,
    module: &ModuleId,
    inventory: &PackageInventory,
    files: &[ImportDeclaredFile],
) {
    if module.0 == "org.junk.music"
        && collector_modules::music::files::is_file_package(
            &inventory
                .files
                .iter()
                .map(|file| file.display_name.clone())
                .collect::<Vec<_>>(),
        )
    {
        // The ordered inventory supplies names. Its fingerprint binds file IDs and bytes.
        // Only explicit playback choices need to be carried into the worker.
        if files.iter().any(|file| file.album_selected.is_some()) {
            selection["album_selection"] = serde_json::json!(
                files
                    .iter()
                    .map(|file| file.album_selected)
                    .collect::<Vec<_>>()
            );
        }
    } else {
        selection["files"] = serde_json::json!(files);
    }
}

fn completed_snapshot_id(result: Option<&serde_json::Value>) -> Option<SnapshotId> {
    let result = result?;
    result
        .get("completion")
        .unwrap_or(result)
        .get("snapshot_id")
        .and_then(serde_json::Value::as_str)
        .and_then(|value| value.parse().ok())
}

fn safe_package_title(name: &str) -> Result<String> {
    if name.is_empty()
        || name.len() > 4096
        || name.contains(['/', '\\'])
        || name.chars().any(char::is_control)
    {
        return Err(Error::Invalid(
            "package name must be a direct, bounded name".into(),
        ));
    }
    let title = name
        .rsplit_once('.')
        .filter(|(_, extension)| !extension.is_empty() && extension.len() <= 16)
        .map_or(name, |(stem, _)| stem)
        .replace(['_', '-'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if title.is_empty() {
        Ok(name.to_owned())
    } else {
        Ok(title)
    }
}

/// Narrow policy for new intake only. Unknown and other hidden files are originals.
/// Adapters pass `directory` when deciding whether to descend into a directory.
pub fn is_intake_housekeeping(name: &str, directory: bool) -> bool {
    let parts = name.split('/').collect::<Vec<_>>();
    parts.iter().enumerate().any(|(index, part)| {
        matches!(*part, "#recycle" | "@eaDir") && (directory || index + 1 < parts.len())
    }) || (!directory && parts.last() == Some(&".DS_Store"))
}

/// Reserved direct inbox recovery directory; never a generic package-file filter.
pub fn is_inbox_cleanup_directory(name: &str) -> bool {
    name.strip_prefix(".collector-cleanup-")
        .is_some_and(|id| id.parse::<ImportId>().is_ok())
}

fn signed_packages(packages: &[IngestPlanPackage]) -> Vec<IngestPlanPackage> {
    packages
        .iter()
        .cloned()
        .map(|mut package| {
            package.music_layout = None;
            package
        })
        .collect()
}

/// Keep original names intact while discovering children of a browser-selected root.
pub(crate) fn discovery_names(
    files: &[UploadFile],
    directory: Option<&str>,
) -> Result<Vec<PackageFileName>> {
    let prefix = directory.map(|name| format!("{name}/"));
    if directory.is_some_and(|name| {
        name.is_empty() || name.contains(['/', '\\']) || matches!(name, "." | "..")
    }) {
        return Err(Error::Invalid(
            "Choose one direct browser directory.".into(),
        ));
    }
    files
        .iter()
        .map(|file| {
            let name = match &prefix {
                Some(prefix) => file.name.strip_prefix(prefix).ok_or_else(|| {
                    Error::Invalid("File is outside the selected directory.".into())
                })?,
                None => &file.name,
            };
            PackageFileName::new(name)
        })
        .collect()
}

/// The copy an import records on the entry it creates. Add to library names
/// copies by their reviewed copy label; a single import uses one fixed copy.
fn automatic_copy(intent: &GuidedIngestIntent) -> (SpecimenId, String) {
    match &intent.bulk_context {
        Some(context) => (context.copy_id, context.copy_label.clone()),
        None => (
            SpecimenId(super::deterministic_inventory_uuid(
                intent.user_id,
                "guided-import-copy",
                &intent.import_id.to_string(),
            )),
            "Imported copy".into(),
        ),
    }
}

fn validate_plan_files(files: &[UploadFile]) -> Result<()> {
    validate_intake_files(files, 10_000)
}
/// A file name to quote in a message, cut short if it is very long.
fn shown_name(name: &str) -> String {
    let mut shown = name.chars().take(200).collect::<String>();
    if shown.len() < name.len() {
        shown.push('…');
    }
    shown
}

pub(crate) fn validate_intake_files(files: &[UploadFile], limit: usize) -> Result<()> {
    if files.is_empty() || files.len() > limit {
        return Err(Error::Invalid(format!(
            "Inventory must contain 1–{limit} files. Split larger selections into another import."
        )));
    }
    let total = files
        .iter()
        .try_fold(0u64, |sum, file| sum.checked_add(file.bytes.0))
        .ok_or_else(|| Error::Invalid("package byte count overflows".into()))?;
    if total > i64::MAX as u64 {
        return Err(Error::Invalid(
            "package byte count exceeds storage limits".into(),
        ));
    }
    let mut names = BTreeMap::new();
    for file in files {
        if file.name.is_empty() {
            return Err(Error::Invalid(
                "This folder has a file with no name, so it can't be imported.".into(),
            ));
        }
        if file.name.len() > 4096
            || file.name.starts_with('/')
            || file
                .name
                .split('/')
                .any(|part| part.is_empty() || matches!(part, "." | ".."))
        {
            return Err(Error::Invalid(format!(
                "This folder can't be imported because of the file “{}”: its name has an empty part, “.” or “..”, starts with “/”, or is too long.",
                shown_name(&file.name)
            )));
        }
        let key = collector_core::archive_relative_path(&file.name).to_lowercase();
        if let Some(earlier) = names.insert(key, file.name.as_str()) {
            return Err(Error::Invalid(if earlier == file.name {
                format!(
                    "This folder lists the file “{}” twice, so it can't be imported.",
                    shown_name(&file.name)
                )
            } else {
                format!(
                    "This folder can't be imported because the files “{}” and “{}” would be saved under the same name (names that differ only in upper and lower case count as the same).",
                    shown_name(earlier),
                    shown_name(&file.name)
                )
            }));
        }
        if let Some(digest) = &file.sha256 {
            Digest::new(HashAlgorithm::Sha256, digest.clone())?;
        }
    }
    Ok(())
}

impl CollectionService {
    /// Reconciles accepted guided work after a process restart. Ordinary
    /// transitions also call `advance_guided_ingest`; this bounded sweep only
    /// closes the crash window between a durable transition and its next job.
    pub fn resume_guided_ingests(&self) -> Result<()> {
        self.provisional_imports.reconcile_removed_item_work()?;
        self.refresh_guided_preparation_failures()?;
        let staging_result = self
            .provisional_imports
            .reconcile_import_publication_stages();
        let cleanup_result = self.provisional_imports.reconcile_guided_cleanup();
        self.jobs
            .reconcile_work_history(&mut |user, target| self.settle_work_clear(user, target))?;
        let mut after = None;
        loop {
            let ids = self
                .provisional_imports
                .resumable_guided_ingest_ids(after, 256)?;
            if ids.is_empty() {
                break;
            }
            after = ids.last().copied();
            for id in ids {
                self.reconcile_guided_ingest(id)?;
            }
        }
        staging_result.and(cleanup_result)
    }

    pub fn resumable_guided_inbox_imports(
        &self,
        after: Option<ImportId>,
    ) -> Result<Vec<ImportView>> {
        Ok(self
            .provisional_imports
            .resumable_guided_inbox_records(after, 256)?
            .into_iter()
            .map(|record| record.view)
            .collect())
    }

    /// Host recovery reports a bounded, path-free source diagnostic.
    pub fn report_guided_staging_failure(&self, id: ImportId, message: &str) -> Result<()> {
        let mut intent = self
            .provisional_imports
            .guided_ingest_intent(id)?
            .ok_or(Error::NotFound)?;
        if !intent.cancelled && intent.enrichment_error.as_deref() != Some(message) {
            intent.enrichment_error = Some(message.chars().take(512).collect());
            intent.updated_at = self.authentication.now();
            self.provisional_imports.save_guided_ingest_intent(intent)?;
        }
        Ok(())
    }

    pub fn ensure_guided_inbox_staging(&self, id: ImportId, source_locator: &str) -> Result<JobId> {
        let intent = self
            .provisional_imports
            .guided_ingest_intent(id)?
            .ok_or(Error::NotFound)?;
        let record = self.provisional_imports.import_record(id)?;
        if record.user_id != intent.user_id
            || record.view.source.kind != ImportSourceKind::Inbox
            || record.view.phase != ImportPhase::Staging
        {
            return Err(Error::Conflict);
        }
        self.content_write_eligibility_for_user(intent.user_id, record.view.collection_id)?;
        let id = super::deterministic_job_id(
            intent.user_id,
            "guided.inbox.stage",
            &record.view.id.to_string(),
        );
        self.jobs.enqueue_job(JobSpec {
            id,
            user_id: intent.user_id,
            collection_id: Some(record.view.collection_id),
            item_id: None,
            kind: "import_staging".into(),
            phase: "queued".into(),
            total_units: record.view.files.iter().map(|file| file.bytes.0).sum(),
            request: serde_json::json!({
                "import_id": record.view.id,
                "source_locator": source_locator,
                "guided": true,
            }),
            frozen_input: None,
        })
    }

    pub fn plan_ingest(&self, actor: &Principal, command: PlanIngestCommand) -> Result<IngestPlan> {
        if command.packages.is_empty() || command.packages.len() > 64 {
            return Err(Error::Invalid(
                "guided intake accepts 1..=64 packages".into(),
            ));
        }
        let eligibility = self.content_write_eligibility(actor, command.collection_id)?;
        let mut packages = Vec::with_capacity(command.packages.len());
        for (position, package) in command.packages.iter().enumerate() {
            let mut package = package.clone();
            validate_plan_files(&package.files)?;
            if let Some(selected) = package.anchor_file_index {
                let selected_name = package
                    .files
                    .get(selected)
                    .ok_or_else(|| Error::Invalid("Invalid anchor file index".into()))?
                    .name
                    .clone();
                package
                    .files
                    .retain(|file| !is_intake_housekeeping(&file.name, false));
                package.anchor_file_index = Some(
                    package
                        .files
                        .iter()
                        .position(|file| file.name == selected_name)
                        .ok_or_else(|| {
                            Error::Invalid(
                                "A housekeeping file cannot be an analysis anchor".into(),
                            )
                        })?,
                );
            } else {
                package
                    .files
                    .retain(|file| !is_intake_housekeeping(&file.name, false));
            }
            let digital = eligibility.owner.0 == "org.junk.music"
                && collector_modules::music::files::is_file_package(
                    &package
                        .files
                        .iter()
                        .map(|f| PackageFileName::new(f.name.clone()))
                        .collect::<Result<Vec<_>>>()?,
                );
            for file in &mut package.files {
                if file.visibility.is_none() {
                    file.visibility = Some(default_import_visibility(digital, &file.name));
                }
            }
            validate_plan_files(&package.files)?;
            let default_title = safe_package_title(&package.source.package_name)?;
            let readiness = self
                .modules
                .import_readiness(
                    &eligibility.owner,
                    &package
                        .files
                        .iter()
                        .map(|file| PackageFileName::new(file.name.clone()))
                        .collect::<Result<Vec<_>>>()?,
                    package.anchor_file_index,
                )
                .map_err(Error::from)?;
            let anchors = readiness.anchors;
            let blockers = readiness.blockers;
            let analysis_available = self
                .modules
                .capability_contract(&CapabilityId::new(format!(
                    "{}.import-analysis",
                    eligibility.owner.0
                ))?)
                .is_ok()
                && !blockers.iter().any(|issue| issue.blocks_analysis);
            let metadata_available = if eligibility.owner.0 == "org.junk.games" {
                !self
                    .processing
                    .active_game_snapshots(command.collection_id)?
                    .is_empty()
            } else if eligibility.owner.0 == "org.junk.music" {
                self.streaming_providers
                    .contains_key(collector_modules::music::MUSICBRAINZ_PROVIDER_ID)
                    && self
                        .catalog_parsers
                        .contains_key(collector_modules::music::MUSICBRAINZ_PROVIDER_ID)
            } else {
                false
            };
            let artwork_available = eligibility.owner.0 == "org.junk.music"
                && self
                    .streaming_providers
                    .contains_key(collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID)
                && self
                    .catalog_parsers
                    .contains_key(collector_modules::music::COVER_ART_ARCHIVE_PROVIDER_ID);
            if let Some(purchase) = &package.purchase {
                purchase.validate()?;
            }
            let file_audio = eligibility.owner.0 == "org.junk.music"
                && collector_modules::music::files::is_file_package(
                    &package
                        .files
                        .iter()
                        .map(|f| PackageFileName::new(f.name.clone()))
                        .collect::<Result<Vec<_>>>()?,
                );
            if package.purchase.is_some() && !file_audio {
                return Err(Error::Invalid(
                    "Purchase details apply to downloaded music folders.".into(),
                ));
            }
            let music_layout = if file_audio {
                Some(
                    collector_modules::music::files::import_layout(
                        &package
                            .files
                            .iter()
                            .map(|file| file.name.clone())
                            .collect::<Vec<_>>(),
                        package.album_tracks.as_deref(),
                    )
                    .map_err(Error::from)?,
                )
            } else {
                if package.album_tracks.is_some() {
                    return Err(Error::Invalid(
                        "Choosing album playback files needs a downloaded music folder.".into(),
                    ));
                }
                None
            };
            let analysis_blocked = blockers.iter().any(|issue| issue.blocks_analysis);
            let (preparation_available, preparation_reason) = if eligibility.owner.0
                == "org.junk.music"
            {
                if file_audio
                    && !package
                        .files
                        .iter()
                        .any(|file| file.name.to_ascii_lowercase().ends_with(".wav"))
                {
                    // Nothing to warn about: these play as they are, and a FLAC
                    // copy is only made when someone asks for one.
                    (false, None)
                } else if let Some(files) = collector_modules::review::missing_playable(
                    &eligibility.owner.0,
                    &package
                        .files
                        .iter()
                        .map(|f| f.name.as_str())
                        .collect::<Vec<_>>(),
                ) {
                    // The folder's blocker already says there is nothing to
                    // play; nobody asked about FLAC.
                    let _ = files;
                    (false, None)
                } else if analysis_blocked {
                    (
                        false,
                        Some(
                            "Choose which file describes the CD (its .cue or .toc) before making a FLAC copy."
                                .into(),
                        ),
                    )
                } else {
                    match self.encoder_availability(&ConversionProfile::Flac) {
                        EncoderAvailability::Available { .. } => (true, None),
                        // Said once for the whole import (`flac_unavailable`),
                        // not on every folder.
                        EncoderAvailability::Unavailable { .. } => (false, None),
                    }
                }
            } else {
                (
                    false,
                    Some("Extra formats on import apply only to music collections.".into()),
                )
            };
            packages.push(IngestPlanPackage {
                album_tracks: package.album_tracks.clone(),
                music_layout,
                purchase: package.purchase.clone(),
                music_actions_available: eligibility.owner.0 == "org.junk.music",
                position: position
                    .try_into()
                    .map_err(|_| Error::Invalid("Too many folders.".into()))?,
                source: package.source.clone(),
                files: package.files.clone(),
                default_title,
                anchors,
                blockers,
                analysis_available,
                metadata_available: file_audio || metadata_available,
                artwork_available: file_audio || artwork_available,
                preparation_available,
                preparation_reason,
            });
        }
        let token = Digest::sha256(
            &serde_json::to_vec(&(
                command.collection_id,
                &eligibility.binding,
                &signed_packages(&packages),
            ))
            .map_err(|error| Error::Invalid(error.to_string()))?,
        )
        .hex;
        Ok(IngestPlan {
            collection_id: command.collection_id,
            token,
            packages,
            opus_import: if eligibility.owner.0 == "org.junk.music" {
                Some(self.care.cd_settings(command.collection_id)?.opus_import)
            } else {
                None
            },
            flac_unavailable: self.flac_unavailable(&eligibility.owner),
        })
    }

    /// Why no folder of this collection type can get a FLAC copy on this
    /// server (no FLAC encoder). Only types with playback make extra formats.
    pub(crate) fn flac_unavailable(&self, owner: &ModuleId) -> Option<String> {
        if !self
            .modules
            .descriptors()
            .iter()
            .any(|descriptor| descriptor.id == *owner && descriptor.supports_listening)
        {
            return None;
        }
        match self.encoder_availability(&ConversionProfile::Flac) {
            EncoderAvailability::Available { .. } => None,
            EncoderAvailability::Unavailable { reason } => Some(reason),
        }
    }

    pub fn start_ingest(
        &self,
        actor: &Principal,
        command: StartIngestCommand,
        context: &CommandContext,
    ) -> Result<AcceptedIngest> {
        self.start_ingest_with_preflight(actor, command, context, |_| Ok(()))
    }

    /// The host supplies filesystem preflight, executed only for a new receipt.
    pub fn start_ingest_with_preflight(
        &self,
        actor: &Principal,
        command: StartIngestCommand,
        context: &CommandContext,
        preflight: impl FnOnce(&IngestPlan) -> Result<()>,
    ) -> Result<AcceptedIngest> {
        self.authorize(actor, command.plan.collection_id, Action::Curate)?;
        if let Some(purchase) = &command.purchase {
            purchase.validate()?;
        }
        if command.purchase.is_some()
            && command.plan.packages.iter().any(|package| {
                !package.music_actions_available
                    || package.anchors.iter().any(|a| a.selected)
                    || !collector_modules::music::files::is_file_package(
                        &package
                            .files
                            .iter()
                            .map(|f| PackageFileName::new(f.name.clone()))
                            .collect::<Result<Vec<_>>>()
                            .unwrap_or_default(),
                    )
            })
        {
            return Err(Error::Invalid(
                "Purchase details apply to downloaded music folders.".into(),
            ));
        }

        if command.destination.is_some() && command.plan.packages.len() != 1 {
            return Err(Error::Invalid(
                "An existing entry accepts one folder at a time.".into(),
            ));
        }
        let explicit_profile = command
            .audio_preparation
            .map(ImportAudioPreparation::profile)
            .transpose()?
            .flatten();
        if command.prepare_music && command.audio_preparation.is_some() {
            return Err(Error::Invalid("Choose one extra format option.".into()));
        }
        if command.analysis == IngestAnalysisPolicy::PreserveOnly
            && (command.enrichment != IngestEnrichmentPolicy::None
                || command.prepare_music
                || explicit_profile.is_some())
        {
            return Err(Error::Invalid(
                "preservation without analysis cannot request enrichment or music preparation"
                    .into(),
            ));
        }
        if command.clean_reimport.is_some()
            && (command.destination.is_none() || command.plan.packages.len() != 1)
        {
            return Err(Error::Invalid(
                "clean reimport requires one package and an existing destination".into(),
            ));
        }
        let views = self.execute_command(actor, context, "ingest.start", &command, |effects| {
            preflight(&command.plan)?;
            let replanned = self.plan_ingest(
                actor,
                PlanIngestCommand {
                    collection_id: command.plan.collection_id,
                    packages: command
                        .plan
                        .packages
                        .iter()
                        .map(|package| IngestPackageSelection {
                            album_tracks: package.album_tracks.clone(),
                            purchase: package.purchase.clone(),
                            source: package.source.clone(),
                            files: package.files.clone(),
                            anchor_file_index: package
                                .anchors
                                .iter()
                                .find(|anchor| anchor.selected)
                                .map(|anchor| anchor.file_index),
                        })
                        .collect(),
                },
            )?;
            if replanned.token != command.plan.token
                || serde_json::to_value(signed_packages(&replanned.packages))
                    .map_err(|error| Error::Invalid(error.to_string()))?
                    != serde_json::to_value(signed_packages(&command.plan.packages))
                        .map_err(|error| Error::Invalid(error.to_string()))?
            {
                return Err(Error::Conflict);
            }
            if command.analysis != IngestAnalysisPolicy::PreserveOnly
                && replanned.packages.iter().any(|package| {
                    package
                        .music_layout
                        .as_ref()
                        .is_some_and(|layout| layout.needs_attention)
                })
            {
                return Err(Error::Invalid(
                    "Check the album's playback files before importing this layout.".into(),
                ));
            }
            if (command.prepare_music || explicit_profile == Some(ConversionProfile::Flac))
                && let Some(package) = replanned
                    .packages
                    .iter()
                    .find(|package| !package.preparation_available)
            {
                return Err(Error::Unavailable(
                    package
                        .preparation_reason
                        .clone()
                        .or_else(|| replanned.flac_unavailable.clone())
                        .unwrap_or_else(|| {
                            "These files already play as they are; no FLAC copy is needed.".into()
                        }),
                ));
            }
            let (records, intents) =
                self.build_guided_import_records(actor.user_id, &command, context.key())?;
            effects.accept_guided_imports(records, intents)
        })?;
        for view in &views {
            self.reconcile_guided_ingest(view.id)?;
        }
        Ok(AcceptedIngest {
            imports: views
                .into_iter()
                .map(|view| self.ingest_summary(actor, view))
                .collect::<Result<Vec<_>>>()?,
            rejected: vec![],
        })
    }

    pub(crate) fn build_guided_import_records(
        &self,
        user: UserId,
        command: &StartIngestCommand,
        key: &str,
    ) -> Result<(Vec<ImportRecord>, Vec<GuidedIngestIntent>)> {
        let eligibility =
            self.content_write_eligibility_for_user(user, command.plan.collection_id)?;
        let now = self.authentication.now();
        if let Some(destination) = &command.destination {
            let item = self.reader.item(destination.item_id)?;
            if item.deleted
                || item.collection_id != command.plan.collection_id
                || item.domain.module != eligibility.owner
                || (command.clean_reimport.is_none()
                    && item.revision != destination.expected_revision)
            {
                return Err(Error::Conflict);
            }
        }
        let mut records = Vec::new();
        let mut intents = Vec::new();
        let default_opus = if eligibility.owner.0 == "org.junk.music"
            && command.clean_reimport.is_none()
            && command.analysis != IngestAnalysisPolicy::PreserveOnly
            && !command.prepare_music
            && command.audio_preparation.is_none()
        {
            // The submitted review already carries its displayed policy.
            // Older requests without one resolve the collection default here.
            let reviewed = match command.plan.opus_import {
                Some(reviewed) => reviewed,
                None => {
                    self.care
                        .cd_settings(command.plan.collection_id)?
                        .opus_import
                }
            };
            reviewed.validate()?;
            reviewed
        } else {
            OpusImportDefault::default()
        };
        for package in &command.plan.packages {
            let profile = if command.prepare_music {
                Some(ConversionProfile::Flac)
            } else {
                command
                    .audio_preparation
                    .unwrap_or_else(|| default_opus.for_package(package))
                    .profile()?
            };
            if profile.is_some() && eligibility.owner.0 != "org.junk.music" {
                return Err(Error::Invalid(
                    "Extra formats on import apply to music collections.".into(),
                ));
            }
            let key = format!("{}:{}", key, package.position);
            let import_id = ImportId(super::deterministic_inventory_uuid(
                user,
                "guided-import",
                &key,
            ));
            let target_item_id = command
                .destination
                .as_ref()
                .map(|value| value.item_id)
                .unwrap_or_else(|| {
                    ItemId(super::deterministic_inventory_uuid(
                        user,
                        "guided-item",
                        &key,
                    ))
                });
            let capture_id = CaptureId(super::deterministic_inventory_uuid(
                user,
                "guided-capture",
                &key,
            ));
            let representation_id = RepresentationId(super::deterministic_inventory_uuid(
                user,
                "guided-representation",
                &key,
            ));
            let empty_digest = Digest::sha256(b"");
            let album_tracks = package.album_tracks.as_ref().map(|tracks| {
                tracks
                    .iter()
                    .map(|track| (track.file_name.as_str(), track))
                    .collect::<BTreeMap<_, _>>()
            });
            let files = package
                .files
                .iter()
                .map(|file| {
                    let supplied = file
                        .sha256
                        .as_ref()
                        .map(|value| Digest::new(HashAlgorithm::Sha256, value.clone()))
                        .transpose()?;
                    if file.bytes.0 == 0
                        && supplied
                            .as_ref()
                            .is_some_and(|value| value != &empty_digest)
                    {
                        return Err(Error::Invalid(
                            "declared digest does not match the empty file".into(),
                        ));
                    }
                    let reviewed = album_tracks
                        .as_ref()
                        .and_then(|tracks| tracks.get(file.name.as_str()));
                    Ok(ImportDeclaredFile {
                        album_selected: album_tracks
                            .as_ref()
                            .filter(|_| collector_modules::music::files::is_audio_name(&file.name))
                            .map(|_| reviewed.is_some()),
                        album_disc_position: reviewed.and_then(|track| track.disc_position),
                        album_display_position: reviewed.and_then(|track| track.display_position),
                        visibility: file.visibility.unwrap_or(Visibility::Shared),
                        name: file.name.clone(),
                        bytes: file.bytes,
                        received_bytes: ByteLength(0),
                        digest: if file.bytes.0 == 0 {
                            Some(empty_digest.clone())
                        } else {
                            supplied
                        },
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            records.push(ImportRecord {
                user_id: user,
                view: ImportView {
                    id: import_id,
                    revision: 1,
                    collection_id: command.plan.collection_id,
                    source: package.source.clone(),
                    files,
                    capture_id,
                    representation_id,
                    association: CaptureAssociation {
                        item_id: command.destination.as_ref().map(|value| value.item_id),
                        ..Default::default()
                    },
                    expected_item_revision: command
                        .destination
                        .as_ref()
                        .map(|value| value.expected_revision),
                    candidates: vec![],
                    limitations: package
                        .blockers
                        .iter()
                        .map(|value| value.message.clone())
                        .collect(),
                    review: None,
                    analysis_job_id: None,
                    phase: if package.files.iter().all(|file| file.bytes.0 == 0) {
                        ImportPhase::Analyzing
                    } else {
                        ImportPhase::Staging
                    },
                    created_at: now,
                    updated_at: now,
                },
            });
            intents.push(GuidedIngestIntent {
                cd_check_settings: if eligibility.owner.0 == "org.junk.music"
                    && command.analysis != IngestAnalysisPolicy::PreserveOnly
                    && package.anchors.iter().any(|anchor| anchor.selected)
                    && package.purchase.is_none()
                    && command.purchase.is_none()
                {
                    let settings = self.care.cd_settings(command.plan.collection_id)?;
                    settings.check_accuraterip_on_ingest.then_some(settings)
                } else {
                    None
                },
                cd_check_error: None,
                purchase: package
                    .purchase
                    .clone()
                    .or_else(|| command.purchase.clone()),
                clean_reimport: command.clean_reimport.clone(),
                bulk_context: None,
                import_id,
                user_id: user,
                plan_token: command.plan.token.clone(),
                target_item_id,
                created_item: command.destination.is_none(),
                default_title: package.default_title.clone(),
                anchor_file_index: package
                    .anchors
                    .iter()
                    .find(|anchor| anchor.selected)
                    .map(|anchor| anchor.file_index),
                analysis: command.analysis,
                enrichment: command.enrichment,
                enrichment_error: None,
                prepare_music: profile.is_some(),
                opus_bitrate_kbps: match profile {
                    Some(ConversionProfile::Opus { bitrate_kbps }) => Some(bitrate_kbps),
                    _ => None,
                },
                preparation_batch_id: None,
                preparation_error: None,
                preparation_skipped: false,
                preparation_skipped_copies: None,
                settled: false,
                cancelled: false,
                created_at: now,
                updated_at: now,
            });
        }
        Ok((records, intents))
    }

    fn ensure_guided_item(
        &self,
        intent: &GuidedIngestIntent,
        record: &ImportRecord,
    ) -> Result<Item> {
        let eligibility =
            self.content_write_eligibility_for_user(intent.user_id, record.view.collection_id)?;
        let digital = eligibility.owner.0 == "org.junk.music"
            && record
                .view
                .files
                .iter()
                .any(|f| collector_modules::music::files::is_audio_name(&f.name))
            && !record.view.files.iter().any(|f| {
                f.name.to_ascii_lowercase().ends_with(".cue")
                    || f.name.to_ascii_lowercase().ends_with(".toc")
            });
        let mut created = false;
        let mut item = match self.reader.item(intent.target_item_id) {
            Ok(item) => {
                if item.deleted || item.collection_id != record.view.collection_id {
                    return Err(Error::Conflict);
                }
                self.modules.inspect(&item.domain).map_err(Error::from)?;
                item
            }
            Err(Error::NotFound) => {
                if !intent.created_item {
                    return Err(Error::NotFound);
                }
                let eligibility = self.content_write_eligibility_for_user(
                    intent.user_id,
                    record.view.collection_id,
                )?;
                let mut item = Item {
                    purchase_orders: vec![],
                    lifecycle: Default::default(),
                    id: intent.target_item_id,
                    collection_id: record.view.collection_id,
                    revision: Revision(0),
                    title: intent.default_title.clone(),
                    subtitle: String::new(),
                    identity_link: ItemIdentityLink::None,
                    domain: ModuleData {
                        module: eligibility.owner.clone(),
                        schema_version: eligibility.schema_version,
                        payload: RawJson::from_json("{}")?,
                    },
                    identity: IdentityState::Unidentified,
                    translations: vec![],
                    identifiers: vec![],
                    specimens: vec![Specimen {
                        id: automatic_copy(intent).0,
                        label: automatic_copy(intent).1,
                        condition: Condition::Unknown,
                        ownership: Ownership::Owned,
                        possession: Possession::Present,
                        components: vec![],
                        acquisition: None,
                        private_notes: None,
                        loans: vec![],
                    }],
                    wishlist: false,
                    captures: vec![],
                    assets: vec![],
                    metadata: MetadataState::default(),
                    deleted: false,
                    updated_at: intent.created_at,
                };
                if digital {
                    item.specimens.clear();
                }
                self.modules.inspect(&item.domain).map_err(Error::from)?;
                created = true;
                self.writer.save(item, Revision(0))?
            }
            Err(error) => return Err(error),
        };
        if let Some(context) = &intent.bulk_context
            && (created
                || record.view.association.item_id != Some(item.id)
                || (!digital && !item.specimens.iter().any(|copy| copy.id == context.copy_id)))
        {
            // Establish every reviewed copy before the first child freezes the
            // album revision. Later packages may finish staging in any order.
            let expected = item.revision;
            let previous_copy_count = item.specimens.len();
            let mut after = None;
            loop {
                let page = self.intake_port.intake_destination_members(
                    intent.user_id,
                    context.intake_id,
                    intent.import_id,
                    after,
                    64,
                )?;
                for member in &page.items {
                    let (target, copy_key) = match &member.destination {
                        IntakeDestination::AlbumGroup { key, copy_key, .. } => (
                            ItemId(super::deterministic_inventory_uuid(
                                intent.user_id,
                                "intake.album",
                                &format!("{}:{key}", context.intake_id),
                            )),
                            copy_key,
                        ),
                        IntakeDestination::Existing {
                            item_id, copy_key, ..
                        } => (*item_id, copy_key),
                        IntakeDestination::Separate => continue,
                    };
                    if target != item.id || member.error.is_some() {
                        continue;
                    }
                    let digital = eligibility.owner.0 == "org.junk.music"
                        && member
                            .plan
                            .files
                            .iter()
                            .any(|f| collector_modules::music::files::is_audio_name(&f.name))
                        && !member.plan.files.iter().any(|f| {
                            let name = f.name.to_ascii_lowercase();
                            name.ends_with(".cue") || name.ends_with(".toc")
                        });
                    if digital {
                        continue;
                    }
                    let id = SpecimenId(super::deterministic_inventory_uuid(
                        intent.user_id,
                        "intake.copy",
                        &format!("{}:{}:{copy_key}", context.intake_id, target),
                    ));
                    if !item.specimens.iter().any(|copy| copy.id == id) {
                        item.specimens.push(Specimen {
                            id,
                            label: copy_key.to_string(),
                            condition: Condition::Unknown,
                            ownership: Ownership::Owned,
                            possession: Possession::Present,
                            components: vec![],
                            acquisition: None,
                            private_notes: None,
                            loans: vec![],
                        });
                    }
                }
                if page.next_cursor.is_none() {
                    break;
                }
                after = Some(page.items.last().ok_or(Error::Conflict)?.position);
            }
            if item.specimens.len() > previous_copy_count {
                item = self.writer.save(item, expected)?;
            }
        }
        if intent.created_item
            && self
                .processing
                .metadata_authority(item.collection_id, item.id)?
                .is_none()
        {
            let mut authority = MetadataAuthority::default();
            if item.title != intent.default_title
                || intent
                    .bulk_context
                    .as_ref()
                    .and_then(|context| context.manual_title.as_ref())
                    .is_some()
            {
                authority.field_overrides.push(MetadataFieldOverride {
                    field: MetadataField::Title,
                    value: item.title.clone(),
                    language: None,
                });
            }
            if !item.subtitle.is_empty() {
                authority.field_overrides.push(MetadataFieldOverride {
                    field: MetadataField::Subtitle,
                    value: item.subtitle.clone(),
                    language: None,
                });
            }
            let display = resolve_metadata_display(&item, &authority, &[], "en")?;
            self.processing.publish_metadata_authority(
                TransactionId(super::deterministic_inventory_uuid(
                    intent.user_id,
                    "guided-default-authority",
                    &intent.import_id.to_string(),
                )),
                MetadataAuthorityRecord {
                    resolution_policy: crate::METADATA_RESOLUTION_POLICY,
                    current_candidates: Some(vec![]),
                    inventory: Some((&item).into()),
                    collection_id: item.collection_id,
                    item_id: item.id,
                    revision: Revision(1),
                    authority,
                    observations: vec![],
                    display: Some(display),
                    updated_at: intent.created_at,
                },
                None,
            )?;
        }
        Ok(item)
    }

    fn guided_analysis_spec(
        &self,
        intent: &GuidedIngestIntent,
        record: &ImportRecord,
    ) -> Result<JobSpec> {
        let eligibility =
            self.content_write_eligibility_for_user(intent.user_id, record.view.collection_id)?;
        let capability = CapabilityId::new(format!("{}.import-analysis", eligibility.owner.0))?;
        let contract = self.modules.capability_contract(&capability)?;
        let inventory = self.processing.package_inventory(
            record.view.collection_id,
            PackageScope::Import(record.view.id),
        )?;
        let readiness = self
            .modules
            .import_readiness(
                &eligibility.owner,
                &inventory
                    .files
                    .iter()
                    .map(|file| file.display_name.clone())
                    .collect::<Vec<_>>(),
                intent.anchor_file_index,
            )
            .map_err(Error::from)?;
        if let Some(issue) = readiness
            .blockers
            .iter()
            .find(|issue| issue.blocks_analysis)
        {
            return Err(Error::Unavailable(issue.message.clone()));
        }
        let fingerprint = self
            .processing
            .recorded_source(record.view.collection_id, inventory.scope)?;
        let snapshot_id = self.processing.active_snapshot(
            record.view.collection_id,
            &ModuleId("org.junk.providers.local-dat".into()),
        )?;
        let job = super::deterministic_job_id(
            intent.user_id,
            "guided.import.analysis",
            &record.view.id.to_string(),
        );
        let mut selection = serde_json::json!({
            "import_id":record.view.id,"representation_id":record.view.representation_id,
            "snapshot_id":snapshot_id,"system":null,"domain":null
        });
        set_import_analysis_files(
            &mut selection,
            &eligibility.owner,
            &inventory,
            &record.view.files,
        );
        if let Some(anchor_file_index) = intent.anchor_file_index {
            selection
                .as_object_mut()
                .expect("guided analysis selection is an object")
                .insert("anchor_file_index".into(), anchor_file_index.into());
        }
        let selected = self
            .modules
            .scan_inputs(&capability, &inventory, &RawJson::from_value(selection))
            .map_err(Error::from)?;
        if !selected.blockers.is_empty() {
            return Err(Error::Invalid(selected.blockers.join(" ")));
        }
        let frozen = FrozenProcessingJob {
            collection_id: record.view.collection_id,
            collection_binding: eligibility.binding,
            operation: capability,
            operation_version: contract.schema_version,
            source: PackageScope::Import(record.view.id),
            source_fingerprint: fingerprint,
            snapshot_id,
            observation_id: ObservationId(job.0),
            selection: selected.selection,
            created_at: intent.created_at,
        };
        Ok(JobSpec {
            id: job,
            user_id: intent.user_id,
            collection_id: Some(record.view.collection_id),
            item_id: Some(intent.target_item_id),
            kind: "import_analysis".into(),
            phase: "queued".into(),
            total_units: 1,
            request: serde_json::json!({"import_id":record.view.id,"module":eligibility.owner,"guided":true}),
            frozen_input: Some(FrozenJobInput::Processing(frozen)),
        })
    }

    fn can_retry_skipped_file_analysis(
        intent: &GuidedIngestIntent,
        view: &ImportView,
        owner: Option<&ModuleId>,
        has_analysis_job: bool,
    ) -> bool {
        // Files saved without reading (by choice, or because analysis
        // couldn't start) can be read later; nothing else is redone here.
        let skipped = match intent.analysis {
            IngestAnalysisPolicy::PreserveOnly => true,
            _ => view
                .limitations
                .iter()
                .any(|message| message.starts_with(ANALYSIS_ADMISSION_LIMITATION)),
        };
        skipped
            && !intent.cancelled
            && view.phase == ImportPhase::Published
            && view.association.item_id == Some(intent.target_item_id)
            && view.analysis_job_id.is_none()
            && !has_analysis_job
            && owner.is_some_and(|module| module.0 == "org.junk.music")
            && collector_modules::music::files::is_file_package(
                &view
                    .files
                    .iter()
                    .filter_map(|file| PackageFileName::new(file.name.clone()).ok())
                    .collect::<Vec<_>>(),
            )
    }

    fn enqueue_guided_publication(
        &self,
        intent: &GuidedIngestIntent,
        record: &ImportRecord,
    ) -> Result<JobId> {
        let job = super::deterministic_job_id(
            intent.user_id,
            "guided.import.publish",
            &record.view.id.to_string(),
        );
        self.jobs.enqueue_job(JobSpec {
            id: job,
            user_id: intent.user_id,
            collection_id: Some(record.view.collection_id),
            item_id: Some(intent.target_item_id),
            kind: "import_publication".into(),
            phase: "queued".into(),
            total_units: record.view.files.iter().map(|file| file.bytes.0).sum(),
            request: serde_json::json!({"import_id":record.view.id,"guided":true}),
            frozen_input: None,
        })
    }

    pub(crate) fn reconcile_guided_ingest(&self, id: ImportId) -> Result<()> {
        let advancement = self.advance_guided_ingest(id);
        if matches!(
            advancement,
            Err(Error::CatalogBusy | Error::ArchiveCheckOverdue)
        ) {
            return advancement;
        }
        if let Err(error) = advancement
            && let Some(mut intent) = self.provisional_imports.guided_ingest_intent(id)?
        {
            intent.enrichment_error = Some(error.to_string().chars().take(512).collect());
            intent.updated_at = self.authentication.now();
            self.provisional_imports.save_guided_ingest_intent(intent)?;
        }
        if let Some(intent) = self.provisional_imports.guided_ingest_intent(id)? {
            self.retire_reassigned_placeholder(&intent)?;
        }
        Ok(())
    }

    /// The committed association and original intent are the durable cleanup
    /// request. Reconciliation retries the gap after the association receipt.
    fn retire_reassigned_placeholder(&self, intent: &GuidedIngestIntent) -> Result<()> {
        if !intent.created_item || (!intent.settled && !intent.cancelled) {
            return Ok(());
        }
        let record = self.provisional_imports.import_record(intent.import_id)?;
        if record.view.phase != ImportPhase::Published {
            return Ok(());
        }
        let capture = self.reader.capture(record.view.capture_id)?;
        if capture.association.item_id.is_none()
            || capture.association.item_id == Some(intent.target_item_id)
        {
            return Ok(());
        }
        if self
            .content_write_eligibility_for_user(intent.user_id, record.view.collection_id)
            .is_err()
        {
            return Ok(());
        }
        // Album groups share one entry; another disc may still be on its way.
        if self
            .provisional_imports
            .unsettled_guided_intent_targets(intent.target_item_id, intent.import_id)?
        {
            return Ok(());
        }
        let item = self.reader.item(intent.target_item_id)?;
        // The copy this import created, whichever importer started it.
        let (copy_id, copy_label) = automatic_copy(intent);
        let automatic_copy = item.specimens.len() == 1
            && item.specimens[0].id == copy_id
            && item.specimens[0].label == copy_label
            && matches!(item.specimens[0].condition, Condition::Unknown)
            && matches!(item.specimens[0].ownership, Ownership::Owned)
            && item.specimens[0].possession == Possession::Present
            && item.specimens[0].components.is_empty()
            && item.specimens[0].acquisition.is_none()
            && item.specimens[0].private_notes.is_none()
            && item.specimens[0].loans.is_empty();
        if item.deleted
            || !item.captures.is_empty()
            || (!item.specimens.is_empty() && !automatic_copy)
            || item.wishlist
            || !item.assets.is_empty()
            || item.title != intent.default_title
            || !item.subtitle.is_empty()
            || item.identity_link != ItemIdentityLink::None
            || item.identity != IdentityState::Unidentified
            || !item.translations.is_empty()
            || !item.identifiers.is_empty()
            || item.domain.payload.parse::<serde_json::Value>()? != serde_json::json!({})
            || serde_json::to_value(&item.metadata).map_err(|e| Error::Storage(e.to_string()))?
                != serde_json::to_value(MetadataState::default())
                    .map_err(|e| Error::Storage(e.to_string()))?
        {
            return Ok(());
        }
        let authority = self
            .processing
            .metadata_authority(item.collection_id, item.id)?;
        if let Some(record) = &authority {
            let authority = metadata::metadata_authority_for_inventory(&item, record)?;
            if serde_json::to_value(authority).map_err(|e| Error::Storage(e.to_string()))?
                != serde_json::to_value(MetadataAuthority::default())
                    .map_err(|e| Error::Storage(e.to_string()))?
            {
                return Ok(());
            }
        }
        match self
            .writer
            .retire_item_if_unchanged(item, authority.map(|value| value.revision))
        {
            Ok(()) | Err(Error::Conflict) => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Why an import that asked for FLAC has none and is not a failure: every
    /// album track it brought is a 32-bit float WAV, which FLAC can't store.
    /// `None` when it has a FLAC batch or error, asked for something else, or
    /// any of its tracks could have a FLAC copy.
    pub(crate) fn guided_flac_skipped(
        &self,
        intent: &GuidedIngestIntent,
        item: ItemId,
        representation: RepresentationId,
    ) -> Result<Option<String>> {
        if !intent.prepare_music
            || intent.preparation_skipped
            || intent.preparation_error.is_some()
            || intent.preparation_batch_id.is_some()
            || ConversionProfile::from_opus_bitrate(intent.opus_bitrate_kbps)?
                != ConversionProfile::Flac
        {
            return Ok(None);
        }
        let item = match self.reader.item(item) {
            Ok(item) => item,
            Err(Error::NotFound) => return Ok(None),
            Err(error) => return Err(error),
        };
        self.guided_flac_impossible_reason(intent.user_id, &item, representation)
    }

    pub(crate) fn advance_guided_ingest(&self, id: ImportId) -> Result<()> {
        let _guard = self
            .guided_transitions
            .lock()
            .map_err(|_| Error::Storage("guided transition lock poisoned".into()))?;
        let Some(mut intent) = self.provisional_imports.guided_ingest_intent(id)? else {
            return Ok(());
        };
        let mut record = self.provisional_imports.import_record(id)?;
        if matches!(
            record.view.phase,
            ImportPhase::Staging | ImportPhase::Analyzing
        ) && !intent.cancelled
            && let Some(representation) = intent
                .clean_reimport
                .as_ref()
                .and_then(|options| options.retained_representation)
        {
            self.content_write_eligibility_for_user(intent.user_id, record.view.collection_id)?;
            self.jobs.enqueue_job(JobSpec {
                    id: deterministic_job_id(intent.user_id, "guided.retained.stage", &id.to_string()),
                    user_id: intent.user_id, collection_id: Some(record.view.collection_id), item_id: Some(intent.target_item_id),
                    kind: "import_staging".into(), phase: "queued".into(), total_units: record.view.files.iter().map(|file|file.bytes.0).sum(),
                    request: serde_json::json!({"import_id":id,"retained_representation_id":representation,"guided":true}), frozen_input: None,
                })?;
        }
        if record.user_id != intent.user_id
            || intent.cancelled
            || intent.settled
            || matches!(
                record.view.phase,
                ImportPhase::Staging | ImportPhase::Cancelled
            )
        {
            return Ok(());
        }
        if intent
            .clean_reimport
            .as_ref()
            .and_then(|options| options.retained_representation)
            .is_some()
        {
            let staging =
                deterministic_job_id(intent.user_id, "guided.retained.stage", &id.to_string());
            if self.jobs.job_record(staging, intent.user_id)?.state != JobState::Completed {
                return Ok(());
            }
        }
        self.content_write_eligibility_for_user(intent.user_id, record.view.collection_id)?;
        let item = self.ensure_guided_item(&intent, &record)?;
        if record.view.phase != ImportPhase::Published
            && record.view.association.item_id != Some(item.id)
        {
            record.view.association = CaptureAssociation {
                item_id: Some(item.id),
                specimen_id: intent
                    .bulk_context
                    .as_ref()
                    .filter(|context| item.specimens.iter().any(|copy| copy.id == context.copy_id))
                    .map(|context| context.copy_id),
                ..Default::default()
            };
            if intent.created_item || intent.bulk_context.is_some() {
                record.view.expected_item_revision = Some(item.revision);
            }
            let revision = record.view.revision;
            record = self.provisional_imports.save_import(record, revision)?;
        }
        if let Some(context) = &intent.bulk_context
            && item.specimens.iter().any(|copy| copy.id == context.copy_id)
            && record.view.association.specimen_id != Some(context.copy_id)
            && record.view.phase != ImportPhase::Published
        {
            record.view.association.specimen_id = Some(context.copy_id);
            record.view.expected_item_revision = Some(item.revision);
            let revision = record.view.revision;
            record = self.provisional_imports.save_import(record, revision)?;
        }
        match record.view.phase {
            ImportPhase::Analyzing => {
                if intent.analysis == IngestAnalysisPolicy::PreserveOnly
                    || (item.domain.module.0 == "org.junk.games"
                        && !record
                            .view
                            .files
                            .iter()
                            .any(|file| file.name.to_ascii_lowercase().ends_with(".cue")))
                {
                    record.view.review = Some(ImportReviewDecision {
                        identity: ImportIdentityDecision::Unidentified,
                        association: record.view.association,
                    });
                    record.view.phase = ImportPhase::AwaitingReview;
                    let revision = record.view.revision;
                    record = self.provisional_imports.save_import(record, revision)?;
                    self.enqueue_guided_publication(&intent, &record)?;
                    return Ok(());
                }
                let jobs = self
                    .provisional_imports
                    .import_job_records(id, intent.user_id)?;
                if jobs
                    .iter()
                    .any(|job| job.kind == "import_analysis" && job.state == JobState::Failed)
                {
                    record.view.review = Some(ImportReviewDecision {
                        identity: ImportIdentityDecision::Unidentified,
                        association: record.view.association,
                    });
                    record.view.phase = ImportPhase::AwaitingReview;
                    let revision = record.view.revision;
                    record = self.provisional_imports.save_import(record, revision)?;
                    self.enqueue_guided_publication(&intent, &record)?;
                    return Ok(());
                }
                if !jobs.iter().any(|job| job.kind == "import_analysis")
                    && let Err(error) = self
                        .guided_analysis_spec(&intent, &record)
                        .and_then(|spec| self.jobs.enqueue_job(spec))
                {
                    let mut next = record.clone();
                    next.view
                        .limitations
                        .push(format!("{ANALYSIS_ADMISSION_LIMITATION}{error}"));
                    next.view.review = Some(ImportReviewDecision {
                        identity: ImportIdentityDecision::Unidentified,
                        association: next.view.association,
                    });
                    next.view.phase = ImportPhase::AwaitingReview;
                    let revision = next.view.revision;
                    let next = self.provisional_imports.save_import(next, revision)?;
                    self.enqueue_guided_publication(&intent, &next)?;
                }
            }
            ImportPhase::AwaitingReview => {
                if record.view.review.is_none() {
                    record.view.review = Some(ImportReviewDecision {
                        identity: if record.view.candidates.len() == 1 {
                            ImportIdentityDecision::Candidate {
                                key: record.view.candidates[0].key.clone(),
                            }
                        } else {
                            ImportIdentityDecision::Unidentified
                        },
                        association: record.view.association,
                    });
                    if intent.created_item || intent.bulk_context.is_some() {
                        record.view.expected_item_revision =
                            Some(self.reader.item(item.id)?.revision);
                    }
                    let revision = record.view.revision;
                    record = self.provisional_imports.save_import(record, revision)?;
                }
                let jobs = self
                    .provisional_imports
                    .import_job_records(id, intent.user_id)?;
                if !jobs.iter().any(|job| job.kind == "import_publication") {
                    self.enqueue_guided_publication(&intent, &record)?;
                }
            }
            ImportPhase::Published => {
                // Identification can be retried against preserved digital files.
                // Its committed result must precede metadata/preparation admission.
                if self
                    .provisional_imports
                    .import_job_records(id, intent.user_id)?
                    .iter()
                    .any(|job| {
                        job.kind == "import_analysis"
                            && matches!(
                                job.state,
                                JobState::Queued | JobState::Running | JobState::CancelRequested
                            )
                    })
                {
                    return Ok(());
                }
                if let Some(context) = &intent.bulk_context
                    && !self.intake_port.intake_album_preservation_settled(
                        intent.user_id,
                        context.intake_id,
                        intent.target_item_id,
                    )?
                {
                    return Ok(());
                }
                if intent.preparation_skipped {
                    self.remove_skipped_preparation_files(&intent, record.view.capture_id)?;
                    // The removal settles its own record; keep this pass's
                    // copy from writing an older one back, and see whether
                    // copies are still left to remove.
                    if let Some(current) = self.provisional_imports.guided_ingest_intent(id)? {
                        intent.preparation_error = current.preparation_error;
                        intent.preparation_skipped_copies = current.preparation_skipped_copies;
                    }
                }
                let current_item = self.reader.item(intent.target_item_id)?;
                if current_item.domain.module.0 == "org.junk.music" {
                    if let Err(error) =
                        self.apply_import_album_selection(&intent, &record, &current_item)
                    {
                        if matches!(error, Error::CatalogBusy | Error::ArchiveCheckOverdue) {
                            return Err(error);
                        }
                        intent.enrichment_error =
                            Some(error.to_string().chars().take(512).collect());
                        if intent.prepare_music && !intent.preparation_skipped {
                            intent.preparation_error = Some(
                                "Save the album's file choices before making an extra format."
                                    .into(),
                            );
                        }
                        // Copies a skipped step still has to remove keep the
                        // import open, so a later pass removes them.
                        intent.settled = !(intent.preparation_skipped
                            && intent.preparation_skipped_copies.is_some());
                        intent.updated_at = self.authentication.now();
                        return self.provisional_imports.save_guided_ingest_intent(intent);
                    }
                    if intent.enrichment_error.is_none() {
                        self.apply_file_tags(&intent, &record, &current_item)?;
                    }
                }
                let enrichment_done = if intent.enrichment == IngestEnrichmentPolicy::None
                    || intent.enrichment_error.is_some()
                {
                    true
                } else {
                    match self.advance_guided_enrichment(&intent, &record) {
                        Ok(done) => done,
                        Err(error) => {
                            intent.enrichment_error =
                                Some(error.to_string().chars().take(512).collect());
                            true
                        }
                    }
                };
                let preparation_done = if intent.preparation_skipped {
                    // Not done while copies are recorded for removal: the
                    // import stays open so a later pass tries again.
                    intent.preparation_skipped_copies.is_none()
                } else if !intent.prepare_music || intent.preparation_error.is_some() {
                    true
                } else {
                    if intent.preparation_batch_id.is_none() {
                        match self.enqueue_guided_music_preparation(
                            intent.user_id,
                            intent.target_item_id,
                            intent.import_id,
                            &ConversionProfile::from_opus_bitrate(intent.opus_bitrate_kbps)?,
                        ) {
                            Ok(batch) => intent.preparation_batch_id = Some(batch),
                            // Every track is a float WAV: no FLAC can be
                            // made, and the originals are all it needs.
                            Err(_)
                                if self
                                    .guided_flac_skipped(
                                        &intent,
                                        current_item.id,
                                        record.view.representation_id,
                                    )?
                                    .is_some() => {}
                            Err(error) => {
                                intent.preparation_error =
                                    Some(error.to_string().chars().take(512).collect());
                            }
                        }
                    }
                    match intent.preparation_batch_id {
                        Some(batch) => {
                            let (done, error, _) =
                                self.guided_music_preparation_outcome(intent.user_id, batch)?;
                            if done {
                                intent.preparation_error = error;
                            }
                            done
                        }
                        None => true,
                    }
                };
                let check_done =
                    if intent.cd_check_settings.is_none() || intent.cd_check_error.is_some() {
                        true
                    } else {
                        match self.advance_ingest_cd_check(&intent, &record) {
                            Ok(done) => done,
                            Err(error) => {
                                intent.cd_check_error =
                                    Some(error.to_string().chars().take(512).collect());
                                true
                            }
                        }
                    };
                intent.settled = enrichment_done && preparation_done && check_done;
                intent.updated_at = self.authentication.now();
                self.provisional_imports.save_guided_ingest_intent(intent)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn advance_guided_enrichment(
        &self,
        intent: &GuidedIngestIntent,
        record: &ImportRecord,
    ) -> Result<bool> {
        let item = self.reader.item(intent.target_item_id)?;
        if self
            .reader
            .capture(record.view.capture_id)?
            .association
            .item_id
            != Some(item.id)
        {
            return Err(Error::Unavailable(
                "Automatic lookups stopped because the import was attached to a different entry"
                    .into(),
            ));
        }
        if item.domain.module.0 == "org.junk.games" {
            return self.advance_guided_game_identification(intent, record, &item);
        }
        if item.domain.module.0 == "org.junk.music" {
            return self.advance_guided_music_metadata(intent, record, &item);
        }
        Ok(true)
    }

    fn advance_guided_music_metadata(
        &self,
        intent: &GuidedIngestIntent,
        record: &ImportRecord,
        item: &Item,
    ) -> Result<bool> {
        let job_id = super::deterministic_job_id(
            intent.user_id,
            "guided.musicbrainz",
            &record.view.id.to_string(),
        );
        match self.jobs.job_record(job_id, intent.user_id) {
            Ok(job) => {
                return match job.state {
                    JobState::Completed => Ok(true),
                    JobState::Failed => Err(Error::Unavailable(job.error.unwrap_or_else(|| {
                        "Looking up metadata failed; the original files are saved".into()
                    }))),
                    JobState::Cancelled => Err(Error::JobCancelled),
                    _ => Ok(false),
                };
            }
            Err(Error::NotFound) => {}
            Err(error) => return Err(error),
        }
        let Some(analysis) = record.view.analysis_job_id else {
            // Files with no audio have nothing to look up. The entry keeps
            // them and Review says so ("No audio found in this folder"), with
            // ways out that can work; a retry here never could.
            let names = record
                .view
                .files
                .iter()
                .map(|file| file.name.as_str())
                .collect::<Vec<_>>();
            if collector_modules::review::missing_playable(&item.domain.module.0, &names).is_some()
            {
                return Ok(true);
            }
            return Err(Error::Unavailable(
                "The files were saved without being read, so there is nothing to look up. Run this import again to read them."
                    .into(),
            ));
        };
        let observation = self
            .processing
            .processing_record(ObservationId(analysis.0))?
            .observation;
        let payload: collector_modules::music::MusicImportAnalysisOutput =
            observation.typed_result.payload.parse()?;
        let lookup = if let Some(manifest) = &payload.file_tracks {
            if !self
                .streaming_providers
                .contains_key(collector_modules::music::MUSICBRAINZ_PROVIDER_ID)
            {
                return Ok(true);
            }
            let capture = self.reader.capture(record.view.capture_id)?;
            let source = capture
                .representations
                .iter()
                .find(|r| r.id == record.view.representation_id)
                .ok_or(Error::Conflict)?;
            let ids = manifest
                .tracks
                .iter()
                .filter(|t| {
                    source
                        .files
                        .get(t.file_index)
                        .is_some_and(|f| f.visibility == Visibility::Shared)
                })
                .filter_map(|t| t.audio.tag("musicbrainz_release_id"))
                .collect::<BTreeSet<_>>();
            if ids.len() != 1 {
                return Ok(true);
            }
            AcquireMetadataCommand::MusicBrainzRelease {
                release_id: ids.first().unwrap().to_string(),
                refresh: false,
                adopt: false,
            }
        } else {
            let structure: collector_modules::music::CdProcessingResult = payload
                .observations
                .first()
                .ok_or_else(|| {
                    Error::Unavailable("Reading the files found no CD layout to look up.".into())
                })?
                .parse()?;
            let collector_modules::music::CdProcessingResult::Layout {
                disc_ids: Some(ids),
                ..
            } = structure
            else {
                return Err(Error::Unavailable(
                    "the supported CD layout produced no MusicBrainz disc identifier".into(),
                ));
            };
            AcquireMetadataCommand::MusicBrainzDisc {
                disc_id: ids.musicbrainz,
                refresh: false,
            }
        };
        let frozen = self.freeze_metadata_resolution(
            intent.user_id,
            item,
            ResolveMetadataCommand {
                lookup,
                acquire_artwork: true,
            },
            SnapshotId(job_id.0),
        )?;
        self.jobs.enqueue_job(JobSpec {id:job_id,user_id:intent.user_id,collection_id:Some(item.collection_id),item_id:Some(item.id),kind:"metadata_resolution".into(),phase:"queued".into(),total_units:36*1024*1024,request:serde_json::json!({"import_id":record.view.id,"guided":true,"metadata_resolution":true}),frozen_input:Some(FrozenJobInput::MetadataResolution(frozen))})?;
        Ok(false)
    }

    /// Every file arrived and was hashed, and the import moved on: the copy is
    /// done even if a later attempt of its job failed after losing its claim.
    /// The store's `IMPORT_NEEDS_YOU` list query applies the same rule.
    fn staging_copied(view: &ImportView) -> bool {
        !matches!(view.phase, ImportPhase::Staging | ImportPhase::Cancelled)
            && view
                .files
                .iter()
                .all(|file| file.received_bytes == file.bytes && file.digest.is_some())
    }

    pub(crate) fn ingest_summary(
        &self,
        actor: &Principal,
        view: ImportView,
    ) -> Result<IngestSummary> {
        let intent = self
            .provisional_imports
            .guided_ingest_intent(view.id)?
            .ok_or(Error::NotFound)?;
        let jobs = self
            .provisional_imports
            .import_job_records(view.id, actor.user_id)?;
        let copied = Self::staging_copied(&view);
        let failed = jobs
            .iter()
            .filter(|job| job.kind != "inbox_cleanup")
            .filter(|job| !(copied && job.kind == "import_staging"))
            .any(|job| {
                job.state == JobState::Failed
                    || super::metadata_artwork_error(&job.kind, job.result.as_ref()).is_some()
            })
            || intent.enrichment_error.is_some()
            || intent.preparation_error.is_some()
            || intent.cd_check_error.is_some();
        let active = jobs
            .iter()
            .filter(|job| job.kind != "inbox_cleanup")
            .any(|job| {
                matches!(
                    job.state,
                    JobState::Queued | JobState::Running | JobState::CancelRequested
                )
            });
        let outcome = if view.phase == ImportPhase::Cancelled || intent.cancelled {
            IngestStepState::Cancelled
        } else if failed {
            IngestStepState::Failed
        } else if active || !intent.settled || !matches!(view.phase, ImportPhase::Published) {
            IngestStepState::Active
        } else if jobs.iter().any(|j| {
            j.kind == "accuraterip_check"
                && j.result
                    .as_ref()
                    .and_then(|r| r.get("completion").unwrap_or(r).get("confirmed"))
                    .and_then(|r| r.as_bool())
                    == Some(false)
        }) {
            IngestStepState::NeedsInput
        } else {
            IngestStepState::Succeeded
        };
        let can_write = self
            .content_write_eligibility(actor, view.collection_id)
            .is_ok();
        let capture_revision = if view.phase == ImportPhase::Published {
            Some(self.reader.capture(view.capture_id)?.revision)
        } else {
            None
        };
        let work = current_import_work(
            self.provisional_imports
                .import_work_records(view.id, actor.user_id)?,
        );
        let view_reviewed = view.review.is_some();
        let target_item_id = if view.phase == ImportPhase::Published {
            self.reader.capture(view.capture_id)?.association.item_id
        } else {
            Some(intent.target_item_id)
        };
        let preparation_note = match target_item_id {
            Some(item) if intent.settled && view.phase == ImportPhase::Published => {
                self.guided_flac_skipped(&intent, item, view.representation_id)?
            }
            _ => None,
        };
        let mut summary = IngestSummary {
            reasons: Vec::new(),
            work,
            import_id: view.id,
            collection_id: view.collection_id,
            package_name: view.source.package_name.clone(),
            source: view.source.kind,
            upload_stopped: view.phase == ImportPhase::Staging
                && view.source.kind == ImportSourceKind::Browser
                && !intent.cancelled
                && self.provisional_imports.upload_interrupted(view.id)?,
            file_count: view.files.len().try_into().unwrap_or(u32::MAX),
            total_bytes: ByteLength(view.files.iter().map(|file| file.bytes.0).sum()),
            target_item_id,
            capture_id: view.capture_id,
            capture_revision,
            phase: view.phase,
            outcome,
            enrichment: intent.enrichment,
            prepare_music: intent.prepare_music,
            preparation_profile: intent
                .prepare_music
                .then(|| ConversionProfile::from_opus_bitrate(intent.opus_bitrate_kbps))
                .transpose()?,
            preparation: intent.prepare_music.then(|| {
                if intent.cancelled || view.phase == ImportPhase::Cancelled {
                    IngestStepState::Cancelled
                } else if intent.preparation_skipped {
                    IngestStepState::Skipped
                } else if intent.preparation_error.is_some() {
                    IngestStepState::Failed
                } else if intent.settled && intent.preparation_batch_id.is_some() {
                    IngestStepState::Succeeded
                } else if preparation_note.is_some() {
                    IngestStepState::Skipped
                } else {
                    IngestStepState::Active
                }
            }),
            preparation_note,
            updated_at: view.updated_at,
            permissions: IngestPermissions {
                can_clean_inbox: can_write
                    && view.source.kind == ImportSourceKind::Inbox
                    && view.phase == ImportPhase::Published
                    && intent.settled
                    && !intent.cancelled
                    && !active,
                can_resume_upload: can_write
                    && !intent.cancelled
                    && view.phase == ImportPhase::Staging
                    && view.source.kind == ImportSourceKind::Browser
                    && intent
                        .clean_reimport
                        .as_ref()
                        .and_then(|options| options.retained_representation)
                        .is_none(),
                can_cancel: can_write
                    && !intent.cancelled
                    && (active || !intent.settled)
                    && view.phase != ImportPhase::Cancelled,
                can_discard: can_write
                    && self
                        .provisional_imports
                        .guided_cleanup_status(view.id)?
                        .is_none()
                    && !matches!(view.phase, ImportPhase::Publishing | ImportPhase::Published),
                can_correct_association: can_write && view.phase == ImportPhase::Published,
            },
        };
        // A guided import still working fills in its own choice and queues
        // the save, so only one that stopped working waits for a choice (the
        // store's `IMPORT_WAITING_ROW` reads the same).
        summary.reasons =
            self.lone_import_reasons(&summary, intent.cancelled, view_reviewed || !intent.settled)?;
        Ok(summary)
    }

    pub fn ingest_detail(&self, actor: &Principal, id: ImportId) -> Result<IngestDetail> {
        let mut record = self.authorized_provisional_import(actor, id)?;
        if record.view.phase == ImportPhase::Published {
            record.view.association = self.reader.capture(record.view.capture_id)?.association;
        }
        if self.provisional_imports.guided_ingest_intent(id)?.is_none() {
            return Err(Error::NotFound);
        }
        let summary = self.ingest_summary(actor, record.view.clone())?;
        let jobs = self
            .provisional_imports
            .import_job_records(id, actor.user_id)?;
        let intent = self.provisional_imports.guided_ingest_intent(id)?.unwrap();
        let mut attempts = Vec::new();
        for job in &jobs {
            if let Some(previous) = job
                .result
                .as_ref()
                .and_then(|value| value.get("prior_failures"))
                .and_then(serde_json::Value::as_array)
            {
                for failure in previous {
                    if let (Some(attempt), Some(failed_at)) = (
                        failure.get("attempt").and_then(serde_json::Value::as_u64),
                        failure.get("failed_at").and_then(serde_json::Value::as_i64),
                    ) {
                        attempts.push(IngestAttemptView {
                            job_id: job.id,
                            step: job.kind.clone(),
                            attempt: attempt as u32,
                            state: JobState::Failed,
                            started_at: None,
                            finished_at: chrono::DateTime::from_timestamp(failed_at, 0),
                            diagnostic: failure
                                .get("error")
                                .and_then(serde_json::Value::as_str)
                                .map(|value| value.chars().take(512).collect()),
                        });
                    }
                }
            }
            attempts.push(IngestAttemptView {
                job_id: job.id,
                step: job.kind.clone(),
                attempt: job.attempt,
                state: job.state.clone(),
                started_at: None,
                finished_at: matches!(
                    job.state,
                    JobState::Completed | JobState::Failed | JobState::Cancelled
                )
                .then_some(job.updated_at),
                diagnostic: job
                    .error
                    .clone()
                    .map(|value| value.chars().take(512).collect()),
            });
        }
        let mut by_kind = BTreeMap::new();
        for job in &jobs {
            by_kind.insert(job.kind.as_str(), job);
        }
        let job_step =
            |name: &str, job: Option<&JobRecord>, skipped: bool, message: Option<String>| {
                if skipped {
                    return IngestStepView {
                        step: name.into(),
                        state: IngestStepState::Skipped,
                        job_id: None,
                        attempt: None,
                        message,
                        retryable: false,
                        skippable: false,
                    };
                }
                let Some(job) = job else {
                    return IngestStepView {
                        step: name.into(),
                        state: if message.is_some() {
                            IngestStepState::Failed
                        } else {
                            IngestStepState::Pending
                        },
                        job_id: None,
                        attempt: None,
                        message,
                        retryable: false,
                        skippable: false,
                    };
                };
                IngestStepView {
                    step: name.into(),
                    state: match job.state {
                        JobState::Queued => IngestStepState::Pending,
                        JobState::Running | JobState::CancelRequested => IngestStepState::Active,
                        JobState::Completed => IngestStepState::Succeeded,
                        JobState::Failed => IngestStepState::Failed,
                        JobState::Cancelled => IngestStepState::Cancelled,
                    },
                    job_id: Some(job.id),
                    attempt: Some(job.attempt),
                    message: job.error.clone().or(message),
                    retryable: !intent.cancelled
                        && (job.state == JobState::Failed
                            || super::metadata_artwork_error(&job.kind, job.result.as_ref())
                                .is_some()),
                    skippable: false,
                }
            };
        let owner = match self.reader.item(intent.target_item_id) {
            Ok(item) => Some(item.domain.module),
            Err(Error::NotFound) => {
                match self.reader.collection(record.view.collection_id)?.binding {
                    CollectionBinding::Assigned { module } => Some(module),
                    CollectionBinding::LegacyUnassigned => None,
                }
            }
            Err(error) => return Err(error),
        };
        let music = owner
            .as_ref()
            .is_some_and(|module| module.0 == "org.junk.music");
        let metadata_job_id = super::deterministic_job_id(
            intent.user_id,
            "guided.musicbrainz",
            &record.view.id.to_string(),
        );
        let artwork_listing_job_id = super::deterministic_job_id(
            intent.user_id,
            "guided.cover-art.listing",
            &record.view.id.to_string(),
        );
        let artwork_image_job_id = super::deterministic_job_id(
            intent.user_id,
            "guided.cover-art.image",
            &record.view.id.to_string(),
        );
        let game_job = if owner
            .as_ref()
            .is_some_and(|module| module.0 == "org.junk.games")
        {
            self.jobs.game_import_job(intent.user_id, record.view.id)?
        } else {
            None
        };
        let metadata_job = if music {
            jobs.iter().find(|job| job.id == metadata_job_id)
        } else {
            game_job.as_ref()
        };
        let metadata_message = metadata_job
            .filter(|job| job.state == JobState::Completed)
            .and_then(|job| completed_snapshot_id(job.result.as_ref()))
            .and_then(|snapshot_id| {
                self.processing
                    .snapshot(SnapshotQuery {
                        collection_id: record.view.collection_id,
                        snapshot_id,
                    })
                    .ok()
            })
            .and_then(|snapshot| {
                snapshot
                    .parsed_observation
                    .parse::<collector_modules::music::MusicBrainzSnapshotObservation>()
                    .ok()
            })
            .map(|observation| match observation.outcome {
                collector_modules::music::MetadataProviderOutcome::NoMatch => {
                    "No MusicBrainz album matched this disc ID. Original files are kept.".into()
                }
                collector_modules::music::MetadataProviderOutcome::Candidates
                    if observation.release_count > 1 =>
                {
                    format!(
                        "{} MusicBrainz albums matched. Choose one on the entry's Identity tab.",
                        observation.release_count
                    )
                }
                collector_modules::music::MetadataProviderOutcome::Candidates => {
                    "Album names were found using the disc ID.".into()
                }
            });
        let artwork_listing_job = jobs.iter().find(|job| job.id == artwork_listing_job_id);
        let artwork_image_job = jobs.iter().find(|job| job.id == artwork_image_job_id);
        let metadata_step = if intent.enrichment == IngestEnrichmentPolicy::None {
            job_step("metadata", None, true, None)
        } else if music && metadata_job.is_some() {
            job_step("metadata", metadata_job, false, metadata_message)
        } else if music
            && intent.settled
            && intent.enrichment_error.is_none()
            && record.view.phase == ImportPhase::Published
        {
            // The import finished without a lookup: it has no audio, this
            // server has no MusicBrainz lookup set up, or the files gave
            // nothing to look up (no single album named in their tags). It
            // isn't waiting.
            let names = record
                .view
                .files
                .iter()
                .map(|file| file.name.as_str())
                .collect::<Vec<_>>();
            let reason = if collector_modules::review::missing_playable("org.junk.music", &names)
                .is_some()
            {
                "Nothing to look up: this import has no audio files. Original files are kept."
            } else if self
                .streaming_providers
                .contains_key(collector_modules::music::MUSICBRAINZ_PROVIDER_ID)
            {
                "Nothing was looked up: the files' tags don't name one MusicBrainz album, so the names come from the tags. Choose an album on the entry's Identity tab to look it up."
            } else {
                "Not available: this server has no MusicBrainz lookup set up, so the names come from the files' own tags. An administrator can see this under Settings → Server file settings → Online lookups and catalogs."
            };
            job_step("metadata", None, true, Some(reason.into()))
        } else if music {
            job_step("metadata", None, false, None)
        } else {
            IngestStepView {
                step: "metadata".into(),
                state: if record.view.phase == ImportPhase::Published {
                    IngestStepState::Succeeded
                } else {
                    IngestStepState::Pending
                },
                job_id: None,
                attempt: None,
                message: None,
                retryable: false,
                skippable: false,
            }
        };
        let artwork_step = if metadata_job.is_some_and(|job| job.kind == "metadata_resolution") {
            let error = metadata_job
                .and_then(|job| job.result.as_ref())
                .and_then(|value| {
                    value
                        .get("completion")
                        .unwrap_or(value)
                        .get("artwork_error")
                })
                .and_then(serde_json::Value::as_str);
            let mut step = job_step("artwork", metadata_job, false, error.map(str::to_string));
            if error.is_some() {
                step.state = IngestStepState::Failed;
            }
            step
        } else if intent.enrichment == IngestEnrichmentPolicy::None || !music {
            job_step("artwork", None, true, None)
        } else {
            job_step(
                "artwork",
                artwork_image_job.or(artwork_listing_job),
                intent.settled && artwork_image_job.is_none() && intent.enrichment_error.is_none(),
                None,
            )
        };
        let preparation_step = if !intent.prepare_music {
            job_step("preparation", None, true, None)
        } else if intent.preparation_skipped {
            job_step(
                "preparation",
                None,
                true,
                Some(self.skipped_preparation_note(&intent, record.view.capture_id)?),
            )
        } else if let Some(error) = intent.preparation_error.clone() {
            IngestStepView {
                step: "preparation".into(),
                state: IngestStepState::Failed,
                job_id: intent.preparation_batch_id,
                attempt: intent
                    .preparation_batch_id
                    .and_then(|id| jobs.iter().find(|job| job.id == id).map(|job| job.attempt)),
                message: Some(error),
                retryable: !intent.cancelled && intent.preparation_batch_id.is_some(),
                skippable: false,
            }
        } else if let Some(batch) = intent.preparation_batch_id {
            let (done, error, note) =
                self.guided_music_preparation_outcome(intent.user_id, batch)?;
            IngestStepView {
                step: "preparation".into(),
                state: if done {
                    if error.is_some() {
                        IngestStepState::Failed
                    } else {
                        IngestStepState::Succeeded
                    }
                } else {
                    IngestStepState::Active
                },
                job_id: Some(batch),
                attempt: jobs
                    .iter()
                    .find(|job| job.id == batch)
                    .map(|job| job.attempt),
                message: error.or(note),
                retryable: false,
                skippable: false,
            }
        } else if let Some(reason) =
            if intent.settled && record.view.phase == ImportPhase::Published {
                match self
                    .reader
                    .capture(record.view.capture_id)?
                    .association
                    .item_id
                {
                    Some(item) => {
                        self.guided_flac_skipped(&intent, item, record.view.representation_id)?
                    }
                    None => None,
                }
            } else {
                None
            }
        {
            IngestStepView {
                step: "preparation".into(),
                state: IngestStepState::Skipped,
                job_id: None,
                attempt: None,
                message: Some(reason),
                retryable: false,
                skippable: false,
            }
        } else {
            job_step("preparation", None, false, None)
        };
        let copied = Self::staging_copied(&record.view);
        let staging_step = if let Some(job) = by_kind.get("import_staging") {
            let mut step = job_step("staging", Some(job), false, None);
            if copied && step.state == IngestStepState::Failed {
                step.state = IngestStepState::Succeeded;
                step.message = None;
                step.retryable = false;
            }
            step
        } else {
            IngestStepView {
                step: "staging".into(),
                state: if record
                    .view
                    .files
                    .iter()
                    .all(|file| file.received_bytes == file.bytes)
                {
                    IngestStepState::Succeeded
                } else {
                    IngestStepState::NeedsInput
                },
                job_id: by_kind.get("import_staging").map(|job| job.id),
                attempt: by_kind.get("import_staging").map(|job| job.attempt),
                message: None,
                retryable: false,
                skippable: false,
            }
        };
        let mut identification = job_step(
            "identification",
            game_job
                .as_ref()
                .or_else(|| by_kind.get("import_analysis").copied()),
            game_job.is_none()
                && record.view.phase == ImportPhase::Published
                && !by_kind.contains_key("import_analysis"),
            // Until the person asks for the tracks to be read after all.
            if intent.analysis == IngestAnalysisPolicy::PreserveOnly
                && !by_kind.contains_key("import_analysis")
            {
                Some("Save originals only was selected. Files were not analyzed or matched to an album or edition.".into())
            } else {
                record.view.limitations.first().cloned()
            },
        );
        identification.retryable |= self
            .content_write_eligibility(actor, record.view.collection_id)
            .is_ok()
            && Self::can_retry_skipped_file_analysis(
                &intent,
                &record.view,
                owner.as_ref(),
                by_kind.contains_key("import_analysis"),
            );
        let mut steps = vec![
            staging_step,
            identification,
            job_step(
                "preservation",
                by_kind.get("import_publication").copied(),
                false,
                None,
            ),
            metadata_step,
            artwork_step,
            preparation_step,
            {
                let job = jobs.iter().find(|j| j.kind == "accuraterip_check");
                let mut step = job_step(
                    "accuraterip",
                    job,
                    intent.cd_check_settings.is_none(),
                    intent.cd_check_error.clone(),
                );
                if job.is_some_and(|j| {
                    j.state == JobState::Completed
                        && j.result
                            .as_ref()
                            .and_then(|r| r.get("completion").unwrap_or(r).get("confirmed"))
                            .and_then(|r| r.as_bool())
                            == Some(false)
                }) {
                    step.state = IngestStepState::NeedsInput;
                    step.message=Some("Audio check finished without confirming this disc. See its AccurateRip result in the album.".into());
                }
                step
            },
        ];
        // The legacy private enrichment_error column also retains coordination
        // failures. Do not attribute that general barrier to a specific stage.
        if let Some(error) = intent.enrichment_error.clone() {
            steps.push(IngestStepView {
                step: "workflow".into(),
                state: IngestStepState::Failed,
                job_id: None,
                attempt: None,
                message: Some(error),
                retryable: !intent.cancelled,
                skippable: false,
            });
        }
        if !music {
            steps.retain(|step| {
                step.step != "preparation" && step.step != "metadata" && step.step != "accuraterip"
            });
        }
        // A skipped step whose removal failed can be skipped again, which
        // tries the removal now instead of waiting for the next try.
        let removal_failed = intent.preparation_skipped
            && intent.preparation_error.is_some()
            && intent.preparation_skipped_copies.is_some();
        for step in &mut steps {
            step.skippable = !intent.cancelled
                && optional_ingest_step(&step.step)
                && (step.state == IngestStepState::Failed
                    || (step.step == "preparation" && removal_failed));
        }
        Ok(IngestDetail {
            inbox_cleanup: self.provisional_imports.inbox_cleanup_status(id)?,
            summary,
            import: record.view,
            steps,
            attempts,
            cleanup: self.provisional_imports.guided_cleanup_status(id)?,
        })
    }

    pub fn ingest_page(
        &self,
        actor: &Principal,
        filter: crate::IngestListFilter,
        cursor: Option<ImportId>,
        limit: u16,
    ) -> Result<Page<IngestSummary>> {
        if let Some(collection) = filter.collection {
            self.authorize(actor, collection, Action::Curate)?;
        }
        let page = self.provisional_imports.guided_import_records(
            actor.user_id,
            &filter,
            cursor,
            limit,
        )?;
        Ok(Page {
            items: page
                .items
                .into_iter()
                .map(|record| {
                    self.authorize(actor, record.view.collection_id, Action::Curate)?;
                    self.ingest_summary(actor, record.view)
                })
                .collect::<Result<Vec<_>>>()?,
            next_cursor: page.next_cursor,
        })
    }

    pub fn discard_ingest(
        &self,
        actor: &Principal,
        id: ImportId,
        expected_revision: u64,
        context: &CommandContext,
    ) -> Result<IngestDiscardResult> {
        let _guard = self
            .guided_transitions
            .lock()
            .map_err(|_| Error::Storage("guided transition lock poisoned".into()))?;
        self.provisional_import_for_write(actor, id)?;
        self.execute_command(
            actor,
            context,
            "ingest.discard",
            &(id, expected_revision),
            |effects| effects.discard_guided_import(id, expected_revision),
        )
    }

    pub fn cancel_ingest(
        &self,
        actor: &Principal,
        id: ImportId,
        expected_revision: u64,
        context: &CommandContext,
    ) -> Result<IngestDetail> {
        let _guard = self
            .guided_transitions
            .lock()
            .map_err(|_| Error::Storage("guided transition lock poisoned".into()))?;
        self.provisional_import_for_write(actor, id)?;
        self.execute_command(
            actor,
            context,
            "ingest.cancel",
            &(id, expected_revision),
            |effects| effects.cancel_guided_import(id, expected_revision),
        )?;
        self.ingest_detail(actor, id)
    }

    pub fn retry_ingest(
        &self,
        actor: &Principal,
        id: ImportId,
        command: RetryIngestCommand,
        context: &CommandContext,
    ) -> Result<IngestDetail> {
        let (record, eligibility) = self.provisional_import_for_write(actor, id)?;
        let mut intent = self
            .provisional_imports
            .guided_ingest_intent(id)?
            .ok_or(Error::NotFound)?;
        if let Some(job_id) = command.job_id {
            let jobs = self
                .provisional_imports
                .import_job_records(id, actor.user_id)?;
            let job = jobs
                .iter()
                .find(|job| job.id == job_id)
                .ok_or(Error::NotFound)?;
            // Each retry records its own command result inside the store, so
            // this closure must return exactly that: nothing for a preparation
            // batch, the retried job for any other step.
            self.execute_command(actor, context, "ingest.retry", &(id, &command), |effects| {
                if job.kind == "music_derivative_batch" {
                    return effects
                        .retry_preparation_batch(job_id, actor.user_id)
                        .map(|()| serde_json::Value::Null);
                }
                if job.state != JobState::Failed
                    && !(job.state == JobState::Completed
                        && super::metadata_artwork_error(&job.kind, job.result.as_ref()).is_some())
                {
                    return Err(Error::Conflict);
                }
                effects
                    .retry_failed_job(job_id, actor.user_id)
                    .and_then(|job| {
                        serde_json::to_value(job).map_err(|e| Error::Storage(e.to_string()))
                    })
            })?;
        } else {
            let result: serde_json::Value =
                self.execute_command(actor, context, "ingest.retry", &(id, &command), |effects| {
                    if intent.cancelled || record.view.phase == ImportPhase::Cancelled {
                        return Err(Error::Conflict);
                    }
                    if record.view.phase == ImportPhase::Published {
                        let mut view = record.view.clone();
                        view.association = self.reader.capture(view.capture_id)?.association;
                        let jobs = self
                            .provisional_imports
                            .import_job_records(id, actor.user_id)?;
                        if Self::can_retry_skipped_file_analysis(
                            &intent,
                            &view,
                            Some(&eligibility.owner),
                            jobs.iter().any(|job| job.kind == "import_analysis"),
                        ) {
                            let mut spec = self.guided_analysis_spec(&intent, &record)?;
                            spec.request["retry_skipped_identification"] = true.into();
                            let job = effects.enqueue_job(spec)?;
                            return Ok(serde_json::json!(job));
                        }
                    }
                    intent.enrichment_error = None;
                    intent.cd_check_error = None;
                    if intent.preparation_batch_id.is_none() {
                        intent.preparation_error = None;
                    }
                    intent.settled = false;
                    intent.updated_at = self.authentication.now();
                    effects.save_guided_ingest_intent(intent)?;
                    Ok(serde_json::Value::Null)
                })?;
            if result.is_null() {
                self.reconcile_guided_ingest(id)?;
            }
        }
        self.ingest_detail(actor, id)
    }

    /// Skip an import's failed optional step. Only making extra formats is
    /// optional today. Skipping stops the step's queued work and removes the
    /// extra formats this step's own track jobs saved for the album (tracks
    /// that succeeded too) and any partial output. A copy another request
    /// wants, or that another request made with the same identity after a
    /// track failed here, stays. Originals are never touched.
    pub fn skip_ingest_step(
        &self,
        actor: &Principal,
        id: ImportId,
        command: SkipIngestStepCommand,
        context: &CommandContext,
    ) -> Result<IngestDetail> {
        let (record, _) = self.provisional_import_for_write(actor, id)?;
        if !optional_ingest_step(&command.step) {
            return Err(Error::Invalid("This step can't be skipped.".into()));
        }
        let intent = self
            .provisional_imports
            .guided_ingest_intent(id)?
            .ok_or(Error::NotFound)?;
        // Already skipped: a repeated request has nothing more to do.
        if !intent.preparation_skipped {
            let detail = self.ingest_detail(actor, id)?;
            if !detail
                .steps
                .iter()
                .any(|step| step.step == command.step && step.skippable)
            {
                return Err(Error::Conflict);
            }
            let copies = self.copies_saved_by_step(&intent, record.view.capture_id)?;
            self.execute_command(actor, context, "ingest.skip", &(id, &command), |effects| {
                effects.skip_guided_preparation(id, actor.user_id, &copies)
            })?;
        } else if intent.preparation_skipped_copies.is_some() {
            // Asked again after a removal failed: try it now.
            self.provisional_imports
                .hasten_skipped_preparation_removal(id)?;
        }
        // Runs on a repeated request too, so a crash after the skip was
        // saved still removes the files.
        self.reconcile_guided_ingest(id)?;
        self.ingest_detail(actor, id)
    }

    /// The copies this import's batch saved that it may remove now: its own
    /// finished track jobs' copies, still listed on the import's originals,
    /// that no other request wants.
    fn copies_saved_by_step(
        &self,
        intent: &GuidedIngestIntent,
        capture_id: CaptureId,
    ) -> Result<Vec<RepresentationId>> {
        let Some(batch) = intent.preparation_batch_id else {
            return Ok(Vec::new());
        };
        let Some(FrozenJobInput::DerivativeBatch(frozen)) =
            self.jobs.frozen_job_input(batch, intent.user_id)?
        else {
            return Ok(Vec::new());
        };
        let capture = self.reader.capture(capture_id)?;
        let mut copies = Vec::new();
        for member in &frozen.members {
            // Copies that were ready before this step aren't its to remove.
            let crate::FrozenPreparationMember::Prepare { job_id, input, .. } = member else {
                continue;
            };
            let copy = input.representation_id;
            if input.capture_id == capture_id
                && capture.representations.iter().any(|r| r.id == copy)
                && self.jobs.preparation_copy_removable(batch, *job_id, copy)?
            {
                copies.push(copy);
            }
        }
        Ok(copies)
    }

    /// Remove the copies a skipped step recorded from its import's original
    /// files, then delete their files and any partial output left beside
    /// them. Runs only while copies are recorded, so it happens once; a crash
    /// part way is finished by a later pass. A failure is shown on the
    /// skipped step and tried again; it never stops the import's other work.
    pub(crate) fn remove_skipped_preparation_files(
        &self,
        intent: &GuidedIngestIntent,
        capture_id: CaptureId,
    ) -> Result<()> {
        let Some(recorded) = intent.preparation_skipped_copies.clone() else {
            return Ok(());
        };
        // After a failure, wait before trying again; the wait grows.
        if !self
            .provisional_imports
            .skipped_preparation_removal_due(intent.import_id)?
        {
            return Ok(());
        }
        let outcome = (|| -> Result<()> {
            let batch = intent.preparation_batch_id.ok_or(Error::Conflict)?;
            let Some(FrozenJobInput::DerivativeBatch(frozen)) =
                self.jobs.frozen_job_input(batch, intent.user_id)?
            else {
                return Err(Error::Conflict);
            };
            // Ask again now: a request made since the skip keeps its copy.
            let mut remove = Vec::new();
            for member in &frozen.members {
                if let crate::FrozenPreparationMember::Prepare { job_id, input, .. } = member
                    && recorded.contains(&input.representation_id)
                    && self.jobs.preparation_copy_removable(
                        batch,
                        *job_id,
                        input.representation_id,
                    )?
                {
                    remove.push(input.representation_id);
                }
            }
            let mut attempts = 0;
            loop {
                let mut capture = self.reader.capture(capture_id)?;
                let expected = capture.revision;
                let before = capture.representations.len();
                let mut kept = Vec::with_capacity(before);
                for representation in std::mem::take(&mut capture.representations) {
                    let made_by_step = remove.contains(&representation.id)
                        && representation.role != RepresentationRole::PreservationMaster
                        && representation.source.is_some()
                        && match self.processing.recipe(RecipeId(representation.id.0)) {
                            Ok(_) => true,
                            Err(Error::NotFound) => false,
                            Err(error) => return Err(error),
                        };
                    if !made_by_step {
                        kept.push(representation);
                    }
                }
                if kept.len() == before {
                    break;
                }
                capture.representations = kept;
                match self.writer.save_capture(capture, expected) {
                    Ok(_) => break,
                    Err(Error::Conflict) if attempts < 3 => attempts += 1,
                    Err(error) => return Err(error),
                }
            }
            // Files of copies no longer listed, and partial output a stopped
            // conversion left in the archive. Conversion scratch lives in
            // temporary files deleted when the conversion ends, and at
            // startup after a crash.
            self.processing.discard_unlisted_derivatives(capture_id)?;
            Ok(())
        })();
        match outcome {
            Ok(()) => self
                .provisional_imports
                .settle_skipped_preparation_removal(intent.import_id, None),
            Err(error @ (Error::CatalogBusy | Error::ArchiveCheckOverdue)) => Err(error),
            Err(error) => self.provisional_imports.settle_skipped_preparation_removal(
                intent.import_id,
                Some(
                    format!(
                        "Removing this step's extra formats didn't finish ({error}). It is tried again later, or now with Skip this step; the originals are kept."
                    )
                    .chars()
                    .take(512)
                    .collect(),
                ),
            ),
        }
    }

    /// What a skipped extra-format step says: that its copies are being
    /// removed, why removing them failed, or whether any copies this step
    /// planned stayed because something else wants them.
    fn skipped_preparation_note(
        &self,
        intent: &GuidedIngestIntent,
        capture_id: CaptureId,
    ) -> Result<String> {
        if let Some(error) = &intent.preparation_error {
            return Ok(error.clone());
        }
        if intent.preparation_skipped_copies.is_some() {
            return Ok("Removing the extra formats this step made…".into());
        }
        let planned = match intent.preparation_batch_id {
            Some(batch) => match self.jobs.frozen_job_input(batch, intent.user_id)? {
                Some(FrozenJobInput::DerivativeBatch(frozen)) => frozen
                    .members
                    .iter()
                    .filter_map(|member| match member {
                        crate::FrozenPreparationMember::Prepare { input, .. } => {
                            Some(input.representation_id)
                        }
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            },
            None => Vec::new(),
        };
        let kept = self
            .reader
            .capture(capture_id)?
            .representations
            .iter()
            .filter(|representation| planned.contains(&representation.id))
            .count();
        Ok(if kept == 0 {
            "Its extra formats were removed; the originals are kept and play as they are.".into()
        } else {
            format!(
                "{kept} {} another request asked for, so {} kept; the rest were removed. The originals are kept.",
                if kept == 1 {
                    "track has an extra format"
                } else {
                    "tracks have extra formats"
                },
                if kept == 1 { "it is" } else { "they are" },
            )
        })
    }

    /// Read each saved extra-format failure again under today's rules, once
    /// per process start. A failure saved by an older version can name
    /// tracks it no longer counts (32-bit float WAVs that can't have FLAC
    /// copies), and it would otherwise stay failed forever. One import that
    /// can't be read keeps its saved text and doesn't stop the others. If
    /// the list of failures can't be read (the database is busy at start),
    /// a later pass tries the whole re-check again.
    fn refresh_guided_preparation_failures(&self) -> Result<()> {
        use std::sync::atomic::Ordering;
        if self
            .preparation_failures_checked
            .swap(true, Ordering::SeqCst)
        {
            return Ok(());
        }
        let mut after = None;
        loop {
            let ids = match self
                .provisional_imports
                .guided_preparation_failures(after, 256)
            {
                Ok(ids) => ids,
                Err(error) => {
                    self.preparation_failures_checked
                        .store(false, Ordering::SeqCst);
                    return Err(error);
                }
            };
            if ids.is_empty() {
                return Ok(());
            }
            after = ids.last().copied();
            for id in ids {
                let _ = self.refresh_guided_preparation_failure(id);
            }
        }
    }

    fn refresh_guided_preparation_failure(&self, id: ImportId) -> Result<()> {
        let Some(intent) = self.provisional_imports.guided_ingest_intent(id)? else {
            return Ok(());
        };
        let (Some(batch), Some(saved)) = (intent.preparation_batch_id, intent.preparation_error)
        else {
            return Ok(());
        };
        let (true, error, _) = self.guided_music_preparation_outcome(intent.user_id, batch)? else {
            return Ok(());
        };
        if error.as_deref() != Some(saved.as_str()) {
            self.provisional_imports
                .replace_guided_preparation_error(id, &saved, error)?;
        }
        Ok(())
    }

    pub fn correct_ingest_association(
        &self,
        actor: &Principal,
        id: ImportId,
        command: CorrectIngestAssociationCommand,
        context: &CommandContext,
    ) -> Result<IngestDetail> {
        let _guard = self
            .guided_transitions
            .lock()
            .map_err(|_| Error::Storage("guided transition lock poisoned".into()))?;
        let (record, _) = self.provisional_import_for_write(actor, id)?;
        if record.view.phase != ImportPhase::Published {
            return Err(Error::Conflict);
        }
        self.execute_command(
            actor,
            context,
            "ingest.association.correct",
            &(id, &command),
            |effects| {
                let target = self
                    .validate_import_association(record.view.collection_id, command.association)?;
                if target.is_some() != command.expected_item_revision.is_some() {
                    return Err(Error::Invalid(
                        "an Item association requires its expected revision".into(),
                    ));
                }
                if let (Some(item), Some(expected)) = (target, command.expected_item_revision)
                    && item.revision != expected
                {
                    return Err(Error::Conflict);
                }
                let mut capture = self.reader.capture(record.view.capture_id)?;
                if capture.revision != command.expected_capture_revision {
                    return Err(Error::Conflict);
                }
                capture.association = command.association;
                effects.save_capture(capture, command.expected_capture_revision)
            },
        )?;
        if let Some(intent) = self.provisional_imports.guided_ingest_intent(id)? {
            self.retire_reassigned_placeholder(&intent)?;
        }
        self.ingest_detail(actor, id)
    }
}

/// Whether an import step may be skipped when it fails: it adds something
/// beside the originals rather than saving them. Only making extra formats
/// can be skipped today.
pub(crate) fn optional_ingest_step(step: &str) -> bool {
    step == "preparation"
}

/// An import's running, waiting and queued tasks, in the order every screen
/// reads them: running first, then cancelling, waiting and queued. Review's
/// rows and Activity both name the import's step from the first one.
pub(crate) fn current_import_work(records: Vec<IngestWorkRecord>) -> Vec<IngestWork> {
    let mut work = records
        .into_iter()
        .filter_map(|job| {
            let state = match job.state {
                JobState::CancelRequested => IngestWorkState::Cancelling,
                JobState::Queued | JobState::Running
                    if job.phase.starts_with("waiting_")
                        || matches!(job.phase.as_str(), "awaiting_source" | "staging") =>
                {
                    IngestWorkState::Waiting
                }
                JobState::Running => IngestWorkState::Running,
                JobState::Queued => IngestWorkState::Queued,
                _ => return None,
            };
            Some(IngestWork {
                shared: job.shared,
                state,
                kind: job.kind,
                phase: job.phase,
                jobs: job.jobs,
            })
        })
        .collect::<Vec<_>>();
    work.sort_by_key(|entry| match entry.state {
        IngestWorkState::Running => 0,
        IngestWorkState::Cancelling => 1,
        IngestWorkState::Waiting => 2,
        IngestWorkState::Queued => 3,
    });
    work
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(names: &[&str]) -> Vec<UploadFile> {
        names
            .iter()
            .map(|name| UploadFile {
                visibility: None,
                name: (*name).into(),
                bytes: ByteLength(1),
                sha256: None,
            })
            .collect()
    }

    fn message(names: &[&str]) -> String {
        match validate_intake_files(&files(names), 10) {
            Err(Error::Invalid(message)) => message,
            other => panic!("{names:?} was not refused: {other:?}"),
        }
    }

    #[test]
    fn a_refused_folder_names_the_file_that_caused_it() {
        let clash = message(&["Disc/01.flac", "disc/01.FLAC"]);
        assert!(clash.contains("folder"), "{clash}");
        assert!(
            clash.contains("Disc/01.flac") && clash.contains("disc/01.FLAC"),
            "{clash}"
        );
        let twice = message(&["01.flac", "02.flac", "01.flac"]);
        assert!(
            twice.contains("folder") && twice.contains("01.flac"),
            "{twice}"
        );
        for unsafe_name in ["../01.flac", "/01.flac", "a//b.flac", "./x.flac"] {
            let refused = message(&["ok.flac", unsafe_name]);
            assert!(
                refused.contains("folder") && refused.contains(unsafe_name),
                "{refused}"
            );
        }
        let long = format!("{}.flac", "a".repeat(5000));
        assert!(
            message(&[long.as_str()]).len() < 1000,
            "a long name is cut short"
        );
        assert!(message(&[""]).contains("folder"));
        assert!(validate_intake_files(&files(&["01.flac", "02.flac", "cover.jpg"]), 10).is_ok());
    }
}
