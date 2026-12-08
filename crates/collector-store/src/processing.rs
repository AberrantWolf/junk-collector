//! Processing archive records and package-reader mechanisms.
use super::*;
use collector_app::{
    MetadataAuthorityRecord, PortableProcessingRecord, ProcessingPort, ProcessingQuery,
    ProcessingReadPort, ProvisionalImportPort, SnapshotPort, SnapshotQuery, SnapshotRecord,
};
use rusqlite::TransactionBehavior;
use sha2::{Digest as _, Sha256};
use std::io::{Read, Seek, Write};

const STREAM_CHUNK: usize = 1024 * 1024;
const SNAPSHOT_LIMIT: u64 = 512 * 1024 * 1024;

fn open_package_file(
    root: &Path,
    path: &Path,
    bytes: ByteLength,
) -> Result<Box<dyn collector_app::MediaReader>> {
    let canonical = fs::canonicalize(path).map_err(storage)?;
    if !canonical.starts_with(fs::canonicalize(root).map_err(storage)?) {
        return Err(Error::Storage("package path escapes storage root".into()));
    }
    let metadata = canonical.metadata().map_err(storage)?;
    if !metadata.is_file() || metadata.len() != bytes.0 {
        return Err(Error::Storage(
            "package file no longer matches its inventory".into(),
        ));
    }
    Ok(Box::new(File::open(canonical).map_err(storage)?))
}

#[derive(Serialize, Deserialize)]
pub(crate) struct ManifestV4 {
    pub(crate) schema_version: u32,
    pub(crate) entity_type: String,
    pub(crate) entity_id: String,
    pub(crate) collection_id: CollectionId,
    pub(crate) revision: Revision,
    pub(crate) record_sha256: String,
    pub(crate) transaction_id: TransactionId,
}

struct V4Target<'a> {
    transaction_id: TransactionId,
    collection_id: CollectionId,
    kind: &'a str,
    id: String,
    revision: Revision,
}

pub(super) fn representation_fingerprint(
    representation: &Representation,
) -> Result<SourceFingerprint> {
    let source = PackageScope::Representation(representation.id);
    SourceFingerprint::calculate(
        source,
        representation
            .files
            .iter()
            .enumerate()
            .map(|(index, file)| PackageFileFingerprint {
                id: stable_file_id(source, index),
                bytes: file.bytes,
                sha256: file.digest.clone(),
            })
            .collect(),
        None,
        std::collections::BTreeMap::new(),
    )
}

fn stable_file_id(scope: PackageScope, index: usize) -> PackageFileId {
    let (kind, id) = scope_columns(scope);
    PackageFileId(stable_private_uuid(&format!(
        "package-file:v1:{kind}:{id}:{index}"
    )))
}

pub(crate) fn scope_columns(scope: PackageScope) -> (&'static str, String) {
    match scope {
        PackageScope::Import(id) => ("import", id.to_string()),
        PackageScope::Representation(id) => ("representation", id.to_string()),
    }
}

/// The newest recorded result of `operation` on the representation's current
/// files, if any.
pub(crate) fn latest_representation_observation(
    db: &Connection,
    representation: &Representation,
    operation: &str,
) -> Result<Option<PortableProcessingRecord>> {
    // An import with no files (older archives) has nothing observed.
    if representation.files.is_empty() {
        return Ok(None);
    }
    let fingerprint = representation_fingerprint(representation)?;
    let raw: Option<String> = db
        .query_row(
            "SELECT record FROM processing_observations WHERE source_scope='representation' AND source_id=? AND operation=? AND json_extract(record,'$.observation.source_fingerprint.digest.hex')=? ORDER BY created_at DESC,created_at_nanos DESC,id DESC LIMIT 1",
            params![
                representation.id.to_string(),
                operation,
                fingerprint.digest.hex
            ],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?;
    let Some(raw) = raw else {
        return Ok(None);
    };
    let record: PortableProcessingRecord = serde_json::from_str(&raw).map_err(storage)?;
    if record.observation.source_fingerprint != fingerprint {
        return Ok(None);
    }
    Ok(Some(record))
}

impl Store {
    pub(crate) fn publish_processing_record_under_writer(
        &self,
        job: JobId,
        record: PortableProcessingRecord,
        cancelled: &mut dyn FnMut() -> Result<bool>,
    ) -> Result<()> {
        record.validate()?;
        {
            let db = lock(&self.db)?;
            validate_processing_reference(&db, &record)?;
        }
        match self.processing_record(record.observation.id) {
            Ok(existing) => {
                return if serde_json::to_value(existing).map_err(storage)?
                    == serde_json::to_value(&record).map_err(storage)?
                {
                    Ok(())
                } else {
                    Err(Error::Storage(
                        "immutable processing observation identity conflicts".into(),
                    ))
                };
            }
            Err(Error::NotFound) => {}
            Err(error) => return Err(error),
        }
        let txid = TransactionId(job.0);
        let result_key = collector_app::processing_result_key(&record)?;
        let canonical: Option<String> = lock(&self.db)?
            .query_row(
                "SELECT id FROM processing_groups WHERE result_key=?",
                [&result_key],
                |r| r.get(0),
            )
            .optional()
            .map_err(storage)?;
        if let Some(canonical) = canonical {
            let occurrence = collector_app::ProcessingOccurrence {
                id: record.observation.id,
                collection_id: record.observation.collection_id,
                result_id: canonical.parse().map_err(storage)?,
                result_key,
                snapshot_id: record.observation.snapshot_id,
                import_rebinding: record.import_rebinding.clone(),
                checked_at: record.observation.created_at,
            };
            self.publish_v4(
                V4Target {
                    transaction_id: txid,
                    collection_id: occurrence.collection_id,
                    kind: "processing_occurrence",
                    id: occurrence.id.to_string(),
                    revision: Revision(1),
                },
                &occurrence,
                None,
                cancelled,
            )?;
        } else {
            self.publish_v4(
                V4Target {
                    transaction_id: txid,
                    collection_id: record.observation.collection_id,
                    kind: "processing_observation",
                    id: record.observation.id.to_string(),
                    revision: Revision(1),
                },
                &record,
                None,
                cancelled,
            )?;
        }
        let mut db = lock(&self.db)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        project_processing(&tx, &record)?;
        tx.execute(
            "UPDATE private.processing_jobs SET output_references=?,checkpoint='published' WHERE job_id=?",
            params![serde_json::to_string(&vec![record.observation.id]).map_err(storage)?,job.to_string()],
        ).map_err(storage)?;
        tx.commit().map_err(storage)?;
        drop(db);
        finish_v3_publication(self, txid)
    }

    fn package_inventory_record(
        &self,
        collection_id: CollectionId,
        source: PackageScope,
    ) -> Result<PackageInventory> {
        let files = match source {
            PackageScope::Import(id) => {
                let record = self.import_record(id)?;
                if record.view.collection_id != collection_id {
                    return Err(Error::Forbidden);
                }
                record
                    .view
                    .files
                    .iter()
                    .enumerate()
                    .map(|(index, file)| {
                        Ok(PackageInventoryFile {
                            id: stable_file_id(source, index),
                            display_name: PackageFileName::new(file.name.clone())?,
                            bytes: file.bytes,
                        })
                    })
                    .collect::<Result<Vec<_>>>()?
            }
            PackageScope::Representation(id) => {
                let capture = capture_for_representation(&*lock(&self.db)?, collection_id, id)?;
                let representation = capture
                    .representations
                    .iter()
                    .find(|value| value.id == id)
                    .ok_or(Error::NotFound)?;
                representation
                    .files
                    .iter()
                    .enumerate()
                    .map(|(index, file)| {
                        Ok(PackageInventoryFile {
                            id: stable_file_id(source, index),
                            display_name: PackageFileName::new(file.name.clone())?,
                            bytes: file.bytes,
                        })
                    })
                    .collect::<Result<Vec<_>>>()?
            }
        };
        PackageInventory::new(collection_id, source, files)
    }

    fn package_file_record(
        &self,
        collection_id: CollectionId,
        source: PackageScope,
        file_id: PackageFileId,
    ) -> Result<Box<dyn collector_app::MediaReader>> {
        let inventory = self.package_inventory_record(collection_id, source)?;
        let index = inventory
            .files
            .iter()
            .position(|file| file.id == file_id)
            .ok_or(Error::NotFound)?;
        match source {
            PackageScope::Import(id) => {
                let uploads = lock(&self.uploads)?;
                let record = self.import_record(id)?;
                if record.view.phase == collector_app::ImportPhase::Published {
                    drop(uploads);
                    let root = self.published_import_payload_root(&record)?;
                    let path = Self::published_import_file_path(&root, &record.view.files[index])?;
                    return Ok(Box::new(File::open(path).map_err(storage)?));
                }
                let path = self
                    .state
                    .join("imports")
                    .join(id.to_string())
                    .join(format!("{index}.part"));
                open_package_file(&self.state, &path, inventory.files[index].bytes)
            }
            PackageScope::Representation(id) => {
                let capture = capture_for_representation(&*lock(&self.db)?, collection_id, id)?;
                let path = if let Some(item_id) = capture.association.item_id {
                    self.representation_path(item_id, id, index)?.0
                } else {
                    let collection = {
                        let db = lock(&self.db)?;
                        collection_path(&db, &self.archive, collection_id)?
                    };
                    collection
                        .join("captures")
                        .join(capture.id.to_string())
                        .join("payload")
                        .join(id.to_string())
                        .join(collector_core::archive_relative_path(
                            inventory.files[index].display_name.as_str(),
                        ))
                };
                open_package_file(&self.archive, &path, inventory.files[index].bytes)
            }
        }
    }

    fn publish_v4<T: Serialize>(
        &self,
        target: V4Target<'_>,
        value: &T,
        payload: Option<(&mut dyn Read, u64, &Digest)>,
        cancelled: &mut dyn FnMut() -> Result<bool>,
    ) -> Result<Option<String>> {
        let transaction_id = target.transaction_id;
        let result = self.publish_v4_attempt(target, value, payload, cancelled);
        // All callers hold the archive writer across this attempt and cleanup.
        // A cancelled, superseded or yielded attempt must not leave a journal
        // that a later Job can collide with before the next server restart.
        // Leave other failures to the caller's existing recovery policy. Committed
        // revisions stay authoritative even if a continuation was interrupted.
        if matches!(
            result,
            Err(Error::JobCancelled
                | Error::CommandInProgress
                | Error::CatalogBusy
                | Error::ArchiveCheckOverdue)
        ) {
            let journals = publication::PublicationJournalStore::new(&self.archive);
            let cleanup = journals.phase(transaction_id).and_then(|phase| {
                if phase
                    .is_some_and(|phase| phase < publication::PublicationPhase::RevisionCommitted)
                {
                    journals.abort(transaction_id)?;
                }
                Ok(())
            });
            // A slow archive check is retried later; a cleanup that the same
            // slow archive also failed must not turn that into a job failure.
            // The journal stays for startup recovery, as before.
            if let Err(error) = cleanup
                && !matches!(result, Err(Error::ArchiveCheckOverdue))
            {
                return Err(error);
            }
        }
        result
    }

    fn publish_v4_attempt<T: Serialize>(
        &self,
        target: V4Target<'_>,
        value: &T,
        payload: Option<(&mut dyn Read, u64, &Digest)>,
        cancelled: &mut dyn FnMut() -> Result<bool>,
    ) -> Result<Option<String>> {
        let V4Target {
            transaction_id,
            collection_id,
            kind,
            id,
            revision,
        } = target;
        let collection = {
            let db = lock(&self.db)?;
            collection_path(&db, &self.archive, collection_id)?
        };
        let record_bytes = serde_json::to_vec_pretty(value).map_err(storage)?;
        let manifest = ManifestV4 {
            schema_version: 4,
            entity_type: kind.into(),
            entity_id: id.clone(),
            collection_id,
            revision,
            record_sha256: Digest::sha256(&record_bytes).hex,
            transaction_id,
        };
        let manifest_bytes = toml::to_string_pretty(&manifest)
            .map_err(storage)?
            .into_bytes();
        let stage_relative = format!(".staging/{transaction_id}");
        let directory = match kind {
            "metadata_authority" => "metadata_authorities",
            _ => {
                if kind.ends_with('y') {
                    return Err(Error::Invalid("unsupported archive record kind".into()));
                } else {
                    ""
                }
            }
        };
        let directory = if directory.is_empty() {
            format!("{kind}s")
        } else {
            directory.into()
        };
        let destination_relative = format!(
            "{}/{directory}/{id}/revisions/{:020}",
            relative(&self.archive, &collection)?,
            revision.0
        );
        if let Some(result) = &self.command_result {
            self.prepare_command(
                "archive",
                &format!("{destination_relative}/record.v4.json"),
                &Digest::sha256(&record_bytes).hex,
                result,
            )?;
        }
        let payload_relative = payload.as_ref().map(|_| {
            format!(
                "{}/{directory}/{id}/payload/source.bin",
                relative(&self.archive, &collection).expect("validated collection path")
            )
        });
        let mut artifacts = Vec::new();
        if let (Some(path), Some((_, _, digest))) = (&payload_relative, &payload) {
            artifacts.push(publication::JournalArtifact {
                kind: publication::ArtifactKind::Payload,
                staged_path: format!("{stage_relative}/source.bin"),
                published_path: path.clone(),
                sha256: digest.hex.clone(),
            });
        }
        artifacts.extend([
            publication::JournalArtifact {
                kind: publication::ArtifactKind::Revision,
                staged_path: format!("{stage_relative}/record.v4.json"),
                published_path: format!("{destination_relative}/record.v4.json"),
                sha256: Digest::sha256(&record_bytes).hex,
            },
            publication::JournalArtifact {
                kind: publication::ArtifactKind::Revision,
                staged_path: format!("{stage_relative}/manifest.v4.toml"),
                published_path: format!("{destination_relative}/manifest.v4.toml"),
                sha256: Digest::sha256(&manifest_bytes).hex,
            },
        ]);
        let journal = publication::PublicationJournal::new(
            transaction_id,
            kind,
            id,
            Some(collection_id),
            Revision(revision.0.saturating_sub(1)),
            revision,
            artifacts,
        )?;
        let journals = publication::PublicationJournalStore::new(&self.archive);
        if let Some(phase) = journals.phase(transaction_id)? {
            if phase >= publication::PublicationPhase::RevisionCommitted {
                return Ok(payload_relative);
            }
            journals.abort(transaction_id)?;
        }
        journals.write_new(&journal)?;
        self.publication_fault
            .check(PublicationFaultPoint::Prepared)?;
        let stage = self.archive.join(&stage_relative);
        fs::create_dir(&stage).map_err(storage)?;
        if let Some((reader, expected_length, expected_digest)) = payload {
            let mut output = File::create(stage.join("source.bin")).map_err(storage)?;
            let mut hasher = Sha256::new();
            let mut length = 0_u64;
            let mut buffer = vec![0; STREAM_CHUNK];
            loop {
                if cancelled()? {
                    return Err(Error::JobCancelled);
                }
                let read = reader.read(&mut buffer).map_err(storage)?;
                if read == 0 {
                    break;
                }
                length = length
                    .checked_add(read as u64)
                    .ok_or_else(|| Error::Invalid("snapshot length overflow".into()))?;
                if length > SNAPSHOT_LIMIT || length > expected_length {
                    return Err(Error::Invalid("snapshot exceeds its frozen length".into()));
                }
                hasher.update(&buffer[..read]);
                output.write_all(&buffer[..read]).map_err(storage)?;
            }
            output.sync_all().map_err(storage)?;
            let digest = Digest::new(HashAlgorithm::Sha256, hex::encode(hasher.finalize()))?;
            if length != expected_length || &digest != expected_digest {
                return Err(Error::Invalid(
                    "streamed snapshot length or digest mismatch".into(),
                ));
            }
        }
        write_new(&stage.join("record.v4.json"), &record_bytes)?;
        write_new(&stage.join("manifest.v4.toml"), &manifest_bytes)?;
        sync_directory(&stage)?;
        journals.advance(transaction_id, publication::PublicationPhase::BytesStaged)?;
        self.publication_fault
            .check(PublicationFaultPoint::BytesStaged)?;
        // Cancellation and the first irreversible rename share a gate. A request
        // that wins the gate aborts staged bytes; once publication wins, callers
        // observe the durable commit and report cancellation as too late.
        let _publication_gate = lock(&self.job_publication_gate)?;
        if cancelled()? {
            return Err(Error::JobCancelled);
        }
        if let Some(path) = &payload_relative {
            let destination = self.archive.join(path);
            fs::create_dir_all(destination.parent().unwrap()).map_err(storage)?;
            fs::rename(stage.join("source.bin"), &destination).map_err(storage)?;
            sync_directory(destination.parent().unwrap())?;
        }
        journals.advance(
            transaction_id,
            publication::PublicationPhase::PayloadPublished,
        )?;
        self.publication_fault
            .check(PublicationFaultPoint::PayloadPublished)?;
        let destination = self.archive.join(&destination_relative);
        fs::create_dir_all(destination.parent().unwrap()).map_err(storage)?;
        fs::rename(&stage, &destination).map_err(storage)?;
        sync_directory(destination.parent().unwrap())?;
        journals.advance(
            transaction_id,
            publication::PublicationPhase::RevisionCommitted,
        )?;
        self.publication_fault
            .check(PublicationFaultPoint::RevisionCommitted)?;
        Ok(payload_relative)
    }

    pub(crate) fn project_v4_records(&self, tx: &rusqlite::Transaction<'_>) -> Result<()> {
        let mut observations = Vec::new();
        let mut occurrences = Vec::new();
        let mut snapshots = Vec::new();
        let mut recipes = Vec::new();
        let mut authorities = std::collections::BTreeMap::new();
        let mut refreshes = std::collections::BTreeMap::new();
        let mut metadata_candidates = std::collections::BTreeMap::<
            (CollectionId, collector_core::ItemId),
            std::collections::BTreeMap<
                collector_core::MetadataCandidateIdentity,
                collector_core::MetadataCandidateObservation,
            >,
        >::new();
        let mut candidate_versions = std::collections::BTreeMap::<
            (
                CollectionId,
                collector_core::ItemId,
                collector_core::MetadataCandidateIdentity,
            ),
            collector_core::MetadataCandidateObservation,
        >::new();
        let mut candidate_last_seen = std::collections::BTreeMap::<
            (
                CollectionId,
                collector_core::ItemId,
                collector_core::MetadataCandidateIdentity,
            ),
            (chrono::DateTime<chrono::Utc>, Revision),
        >::new();
        let purged = crate::collection_management::purged_ids(tx)?;
        for collection_dir in directories(&self.archive.join("collections"))? {
            if crate::collection_management::is_purged_folder(&collection_dir, &purged) {
                continue;
            }
            let collection: Collection = toml::from_str(
                &fs::read_to_string(collection_dir.join("collection.toml")).map_err(storage)?,
            )
            .map_err(storage)?;
            for revision in latest_v4(&collection_dir.join("processing_observations"))? {
                let record: PortableProcessingRecord =
                    read_v4(&revision, collection.id, "processing_observation")?;
                record.validate()?;
                observations.push(record);
            }
            for revision in latest_v4(&collection_dir.join("processing_occurrences"))? {
                let occurrence: collector_app::ProcessingOccurrence =
                    read_v4(&revision, collection.id, "processing_occurrence")?;
                occurrences.push(occurrence);
            }
            for revision in latest_v4(&collection_dir.join("snapshots"))? {
                let record: SnapshotRecord = read_v4(&revision, collection.id, "snapshot")?;
                record.validate()?;
                let payload = revision
                    .parent()
                    .and_then(Path::parent)
                    .unwrap()
                    .join("payload/source.bin");
                let payload = self.resolve_snapshot_payload(&record, &payload)?;
                let (bytes, digest) = crate::files::hash_file(&payload)?;
                if bytes != record.bytes || digest != record.digest {
                    return Err(Error::Storage("archived snapshot payload mismatch".into()));
                }
                snapshots.push((record, relative(&self.archive, &payload)?));
            }
            for revision in latest_v4(&collection_dir.join("conversion_recipes"))? {
                let record: ConversionRecipe =
                    read_v4(&revision, collection.id, "conversion_recipe")?;
                record.validate()?;
                recipes.push((collection.id, record));
            }
            for revision in all_v4(&collection_dir.join("metadata_authorities"))? {
                let record: MetadataAuthorityRecord =
                    read_v4(&revision, collection.id, "metadata_authority")?;
                record.validate()?;
                if record.collection_id != collection.id {
                    return Err(Error::Storage(
                        "metadata authority collection mismatch".into(),
                    ));
                }
                for observation in &record.observations {
                    let value = (record.collection_id, record.item_id, observation.clone());
                    if let Some(old) = refreshes.insert(observation.id, value.clone())
                        && old != value
                    {
                        return Err(Error::Conflict);
                    }
                    for candidate in &observation.candidates {
                        let version_key = (
                            record.collection_id,
                            record.item_id,
                            candidate.identity.clone(),
                        );
                        if let Some(old) = candidate_versions.insert(version_key, candidate.clone())
                            && old != *candidate
                        {
                            return Err(Error::Conflict);
                        }
                        let candidates = metadata_candidates
                            .entry((record.collection_id, record.item_id))
                            .or_default();
                        if let Some(old) = candidates.get(&candidate.identity)
                            && old != candidate
                        {
                            return Err(Error::Conflict);
                        }
                        let seen = (observation.observed_at, record.revision);
                        candidate_last_seen
                            .entry((
                                record.collection_id,
                                record.item_id,
                                candidate.identity.clone(),
                            ))
                            .and_modify(|prev| {
                                if seen > *prev {
                                    *prev = seen;
                                }
                            })
                            .or_insert(seen);
                        candidates.insert(candidate.identity.clone(), candidate.clone());
                        if candidates.len() > 4096 {
                            return Err(Error::Invalid(
                                "metadata candidate history exceeds its bound".into(),
                            ));
                        }
                    }
                }
                let candidates = metadata_candidates
                    .get(&(record.collection_id, record.item_id))
                    .map(|values| values.values().cloned().collect::<Vec<_>>())
                    .unwrap_or_default();
                record.validate_display(&candidates)?;
                authorities.insert(record.item_id, record);
            }
        }
        tx.execute_batch("DELETE FROM processing_members; DELETE FROM processing_groups; DELETE FROM processing_observations; DELETE FROM snapshots; DELETE FROM conversion_recipes; DELETE FROM metadata_authorities; DELETE FROM metadata_candidates; DELETE FROM metadata_refreshes; DELETE FROM metadata_refresh_ids;")
            .map_err(storage)?;
        for (record, path) in snapshots {
            tx.execute(
                "INSERT INTO snapshots(id,collection_id,record,payload_path,created_at) VALUES(?,?,?,?,?)",
                params![
                    record.id.to_string(),
                    record.collection_id.to_string(),
                    serde_json::to_string(&record).map_err(storage)?,
                    path,
                    record.created_at.timestamp()
                ],
            )
            .map_err(storage)?;
        }
        observations.sort_by_key(|record| (record.observation.created_at, record.observation.id));
        for record in observations {
            project_processing(tx, &record)?;
        }
        for occurrence in occurrences {
            let raw: String = tx
                .query_row(
                    "SELECT record FROM processing_observations WHERE id=?",
                    [occurrence.result_id.to_string()],
                    |r| r.get(0),
                )
                .map_err(storage)?;
            let mut record: PortableProcessingRecord =
                serde_json::from_str(&raw).map_err(storage)?;
            if record.observation.collection_id != occurrence.collection_id
                || occurrence.id == occurrence.result_id
            {
                return Err(Error::Storage(
                    "Invalid processing occurrence reference".into(),
                ));
            }
            if collector_app::processing_result_key(&record)? != occurrence.result_key {
                return Err(Error::Storage(
                    "Processing occurrence does not reference an equivalent result".into(),
                ));
            }
            record.observation.id = occurrence.id;
            record.observation.created_at = occurrence.checked_at;
            record.observation.snapshot_id = occurrence.snapshot_id;
            record.import_rebinding = occurrence.import_rebinding;
            record.validate()?;
            if collector_app::processing_result_key(&record)? != occurrence.result_key {
                return Err(Error::Storage(
                    "Processing occurrence result differs from its reference".into(),
                ));
            }
            project_processing(tx, &record)?;
        }
        for (collection, record) in recipes {
            tx.execute(
                "INSERT INTO conversion_recipes(id,collection_id,record) VALUES(?,?,?)",
                params![
                    record.id.to_string(),
                    collection.to_string(),
                    serde_json::to_string(&record).map_err(storage)?
                ],
            )
            .map_err(storage)?;
        }
        for ((collection, item), candidates) in metadata_candidates {
            let mut ordered: Vec<_> = candidates.into_values().collect();
            ordered.sort_by_key(|candidate| {
                (
                    candidate_last_seen
                        .get(&(collection, item, candidate.identity.clone()))
                        .copied(),
                    candidate.identity.clone(),
                )
            });
            for candidate in ordered {
                project_metadata_candidate(tx, collection, item, &candidate)?;
            }
        }
        let mut sorted_refreshes: Vec<_> = refreshes.into_values().collect();
        sorted_refreshes.sort_by_key(|(_, _, obs)| (obs.observed_at, obs.id));
        for (collection, item, observation) in sorted_refreshes {
            tx.execute(
                "INSERT INTO metadata_refreshes(id,collection_id,item_id,record) VALUES(?,?,?,?)",
                params![
                    observation.id.to_string(),
                    collection.to_string(),
                    item.to_string(),
                    serde_json::to_string(&observation).map_err(storage)?
                ],
            )
            .map_err(storage)?;
            tx.execute(
                "INSERT OR IGNORE INTO metadata_refresh_ids(id,collection_id,item_id) VALUES(?,?,?)",
                params![
                    observation.id.to_string(),
                    collection.to_string(),
                    item.to_string()
                ],
            )
            .map_err(storage)?;
        }
        for record in authorities.into_values() {
            tx.execute("INSERT INTO metadata_authorities(id,collection_id,revision,record) VALUES(?,?,?,?)",params![record.item_id.to_string(),record.collection_id.to_string(),record.revision.0,serde_json::to_string(&record).map_err(storage)?]).map_err(storage)?;
            prune_stale_metadata_candidates(tx, &record)?;
            prune_stale_metadata_refreshes(tx, record.collection_id, record.item_id)?;
            project_effective_metadata_search(tx, &record)?;
        }
        Ok(())
    }
}

fn latest_v4(root: &Path) -> Result<Vec<PathBuf>> {
    if !root.try_exists().map_err(storage)? {
        return Ok(Vec::new());
    }
    let mut result = Vec::new();
    for entity in directories(root)? {
        let revisions = entity.join("revisions");
        let mut values = directories(&revisions)?;
        values.sort();
        if let Some(latest) = values.pop() {
            result.push(latest);
        }
    }
    Ok(result)
}

fn all_v4(root: &Path) -> Result<Vec<PathBuf>> {
    if !root.try_exists().map_err(storage)? {
        return Ok(Vec::new());
    }
    let mut result = Vec::new();
    for entity in directories(root)? {
        let revisions = entity.join("revisions");
        let mut values = directories(&revisions)?;
        values.sort();
        result.extend(values);
    }
    Ok(result)
}

pub(crate) fn read_v4<T: serde::de::DeserializeOwned>(
    path: &Path,
    collection: CollectionId,
    kind: &str,
) -> Result<T> {
    let manifest: ManifestV4 =
        toml::from_str(&fs::read_to_string(path.join("manifest.v4.toml")).map_err(storage)?)
            .map_err(storage)?;
    let bytes = fs::read(path.join("record.v4.json")).map_err(storage)?;
    let entity_id = path
        .parent()
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .and_then(|value| value.to_str())
        .ok_or_else(|| Error::Storage("invalid schema-4 entity path".into()))?;
    let revision = path
        .file_name()
        .and_then(|value| value.to_str())
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or_else(|| Error::Storage("invalid schema-4 revision path".into()))?;
    if manifest.schema_version != 4
        || manifest.collection_id != collection
        || manifest.entity_type != kind
        || manifest.entity_id != entity_id
        || manifest.revision != Revision(revision)
        || manifest.record_sha256 != Digest::sha256(&bytes).hex
    {
        return Err(Error::Storage("invalid schema-4 archive envelope".into()));
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(storage)?;
    let body = if kind == "processing_observation" {
        &value["observation"]
    } else {
        &value
    };
    let id_field = if kind == "metadata_authority" {
        "item_id"
    } else {
        "id"
    };
    if body[id_field].as_str() != Some(entity_id)
        || (kind != "conversion_recipe"
            && body["collection_id"].as_str() != Some(collection.to_string().as_str()))
        || (kind == "metadata_authority" && body["revision"].as_u64() != Some(revision))
        || (kind != "metadata_authority" && revision != 1)
    {
        return Err(Error::Storage(
            "archive record identity differs from envelope".into(),
        ));
    }
    // Deserialize the original bytes to preserve lexical raw module envelopes.
    serde_json::from_slice(&bytes).map_err(storage)
}

fn validate_processing_reference(
    tx: &rusqlite::Connection,
    record: &PortableProcessingRecord,
) -> Result<()> {
    if let Some(inputs) = &record.inputs {
        match (&inputs.reference, record.observation.snapshot_id) {
            (Some(reference), Some(id)) => {
                let raw: String = tx
                    .query_row(
                        "SELECT record FROM snapshots WHERE id=? AND collection_id=?",
                        params![id.to_string(), record.observation.collection_id.to_string()],
                        |r| r.get(0),
                    )
                    .map_err(storage)?;
                let snapshot: SnapshotRecord = serde_json::from_str(&raw).map_err(storage)?;
                if snapshot.provider != reference.provider
                    || snapshot.bytes != reference.bytes
                    || snapshot.digest != reference.digest
                    || snapshot.parsed_observation.value().map_err(storage)?
                        != reference.parsed_observation.value().map_err(storage)?
                {
                    return Err(Error::Storage(
                        "Processing reference content does not match its snapshot".into(),
                    ));
                }
            }
            (None, None) => {}
            _ => {
                return Err(Error::Storage(
                    "Processing reference provenance is incomplete".into(),
                ));
            }
        }
    }
    Ok(())
}

fn project_processing(
    tx: &rusqlite::Transaction<'_>,
    record: &PortableProcessingRecord,
) -> Result<()> {
    validate_processing_reference(tx, record)?;
    let (scope, id) = scope_columns(record.observation.source_fingerprint.source);
    tx.execute(
        "INSERT INTO processing_observations(id,collection_id,source_scope,source_id,operation,created_at,created_at_nanos,record) VALUES(?,?,?,?,?,?,?,?)",
        params![
            record.observation.id.to_string(),
            record.observation.collection_id.to_string(),
            scope,
            id,
            record.observation.operation.to_string(),
            record.observation.created_at.timestamp(),
            i64::from(record.observation.created_at.timestamp_subsec_nanos()),
            serde_json::to_string(record).map_err(storage)?
        ],
    ).map_err(storage)?;
    let key = collector_app::processing_result_key(record)?;
    let scan_key = record.inputs.as_ref().map(|v| v.key()).transpose()?;
    tx.execute("INSERT INTO processing_groups(id,result_key,scan_key,first_checked_at,last_checked_at,occurrences) VALUES(?,?,?,?,?,1) ON CONFLICT(result_key) DO UPDATE SET first_checked_at=MIN(first_checked_at,excluded.first_checked_at),last_checked_at=MAX(last_checked_at,excluded.last_checked_at),occurrences=occurrences+1",params![record.observation.id.to_string(),key,scan_key,record.observation.created_at.timestamp_millis(),record.observation.created_at.timestamp_millis()]).map_err(storage)?;
    tx.execute("INSERT INTO processing_members(id,result_id) SELECT ?,id FROM processing_groups WHERE result_key=?",params![record.observation.id.to_string(),key]).map_err(storage)?;
    if let PackageScope::Representation(source) = record.observation.source_fingerprint.source {
        let item: Option<String> = tx
            .query_row(
                "SELECT item_id FROM capture_representations WHERE representation_id=?1",
                [source.to_string()],
                |r| r.get(0),
            )
            .optional()
            .map_err(storage)?
            .flatten();
        if let Some(item) = item {
            music_search::refresh(tx, item.parse().map_err(storage)?)?;
            // A new result (a read of the tracks, an AccurateRip check) can
            // change the entry's reasons: work them out in the same step.
            let raw: Option<String> = tx
                .query_row("SELECT record FROM items WHERE id=?", [&item], |r| r.get(0))
                .optional()
                .map_err(storage)?;
            if let Some(raw) = raw {
                let mut item: Item = serde_json::from_str(&raw).map_err(storage)?;
                crate::hydrate_captures(tx, &mut item)?;
                crate::library_care::project_health(tx, &item)?;
            }
        }
    }
    Ok(())
}

fn project_metadata_candidate(
    tx: &rusqlite::Transaction<'_>,
    collection: CollectionId,
    item: collector_core::ItemId,
    candidate: &collector_core::MetadataCandidateObservation,
) -> Result<()> {
    let key = serde_json::to_string(&candidate.identity).map_err(storage)?;
    let raw = serde_json::to_string(candidate).map_err(storage)?;
    let existing: Option<String> = tx
        .query_row(
            "SELECT record FROM metadata_candidates WHERE item_id=? AND candidate_key=?",
            params![item.to_string(), key],
            |r| r.get(0),
        )
        .optional()
        .map_err(storage)?;
    if let Some(existing) = existing {
        if existing != raw {
            return Err(Error::Conflict);
        }
        return Ok(());
    }
    tx.execute(
        "INSERT INTO metadata_candidates(item_id,collection_id,candidate_key,record) VALUES(?,?,?,?)
         ON CONFLICT(item_id,candidate_key) DO NOTHING",
        params![
            item.to_string(),
            collection.to_string(),
            key,
            serde_json::to_string(candidate).map_err(storage)?
        ],
    )
    .map_err(storage)?;
    Ok(())
}

impl ProcessingReadPort for Store {
    fn scan_result(&self, key: &str) -> Result<Option<collector_app::ProcessingResultGroup>> {
        let db = self.read_db()?;
        db.query_row("SELECT o.record,g.first_checked_at,g.last_checked_at,g.occurrences FROM processing_groups g JOIN processing_observations o ON o.id=g.id WHERE g.scan_key=? ORDER BY g.last_checked_at DESC,g.id DESC LIMIT 1",[key],read_group).optional().map_err(storage)?.map(parse_group).transpose()
    }
    fn grouped_observations(
        &self,
        query: &ProcessingQuery,
    ) -> Result<Page<collector_app::ProcessingResultGroup>> {
        query.validate()?;
        let (scope, source) = scope_columns(query.source);
        let db = self.read_db()?;
        let tx = db.unchecked_transaction().map_err(storage)?;
        let cursor=query.after.map(|id|tx.query_row("SELECT o.created_at,o.created_at_nanos,o.id FROM processing_observations o JOIN processing_groups g ON o.id=g.id WHERE o.id=? AND o.collection_id=? AND o.source_scope=? AND o.source_id=? AND (? IS NULL OR o.operation=?)",params![id.to_string(),query.collection_id.to_string(),scope,source,query.operation.as_ref().map(|op|op.as_str()),query.operation.as_ref().map(|op|op.as_str())],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,String>(2)?))).optional().map_err(storage)?.ok_or(Error::NotFound)).transpose()?;
        let mut stmt=tx.prepare("SELECT o.record,g.first_checked_at,g.last_checked_at,g.occurrences FROM processing_observations o JOIN processing_groups g ON o.id=g.id WHERE o.collection_id=? AND o.source_scope=? AND o.source_id=? AND (? IS NULL OR o.operation=?) AND (? IS NULL OR (o.created_at,o.created_at_nanos,o.id)<(?,?,?)) ORDER BY o.created_at DESC,o.created_at_nanos DESC,o.id DESC LIMIT ?").map_err(storage)?;
        let rows = stmt
            .query_map(
                params![
                    query.collection_id.to_string(),
                    scope,
                    source,
                    query.operation.as_ref().map(ToString::to_string),
                    query.operation.as_ref().map(ToString::to_string),
                    cursor.as_ref().map(|v| v.0),
                    cursor.as_ref().map(|v| v.0),
                    cursor.as_ref().map(|v| v.1),
                    cursor.as_ref().map(|v| v.2.as_str()),
                    i64::from(query.limit) + 1
                ],
                read_group,
            )
            .map_err(storage)?;
        let mut items = rows
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(storage)?
            .into_iter()
            .map(parse_group)
            .collect::<Result<Vec<_>>>()?;
        let next_cursor = if items.len() > usize::from(query.limit) {
            items.truncate(usize::from(query.limit));
            items.last().map(|v| v.observation.id.to_string())
        } else {
            None
        };
        Ok(Page { items, next_cursor })
    }

    fn observations(&self, query: &ProcessingQuery) -> Result<Page<ProcessingObservation>> {
        query.validate()?;
        let (scope, source_id) = scope_columns(query.source);
        let db = self.read_db()?;
        let tx = db.unchecked_transaction().map_err(storage)?;
        let cursor = query.after.map(|after| {
            tx.query_row(
                "SELECT created_at,created_at_nanos,id FROM processing_observations WHERE id=? AND collection_id=? AND source_scope=? AND source_id=? AND (? IS NULL OR operation=?)",
                params![after.to_string(), query.collection_id.to_string(), scope, source_id,
                    query.operation.as_ref().map(ToString::to_string), query.operation.as_ref().map(ToString::to_string)],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, String>(2)?)),
            ).optional().map_err(storage)?.ok_or_else(|| Error::Invalid("invalid processing cursor".into()))
        }).transpose()?;
        let mut statement = tx.prepare(
            "SELECT record FROM processing_observations WHERE collection_id=? AND source_scope=? AND source_id=? AND (? IS NULL OR operation=?) AND (? IS NULL OR (created_at,created_at_nanos,id) < (?,?,?)) ORDER BY created_at DESC,created_at_nanos DESC,id DESC LIMIT ?"
        ).map_err(storage)?;
        let rows = statement
            .query_map(
                params![
                    query.collection_id.to_string(),
                    scope,
                    source_id,
                    query.operation.as_ref().map(ToString::to_string),
                    query.operation.as_ref().map(ToString::to_string),
                    cursor.as_ref().map(|value| value.0),
                    cursor.as_ref().map(|value| value.0),
                    cursor.as_ref().map(|value| value.1),
                    cursor.as_ref().map(|value| value.2.as_str()),
                    i64::from(query.limit) + 1
                ],
                |row| row.get::<_, String>(0),
            )
            .map_err(storage)?;
        let mut items = rows
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(storage)?
            .into_iter()
            .map(|value| {
                serde_json::from_str::<PortableProcessingRecord>(&value)
                    .map(|value| value.observation)
                    .map_err(storage)
            })
            .collect::<Result<Vec<_>>>()?;
        let next_cursor = if items.len() > usize::from(query.limit) {
            items.truncate(usize::from(query.limit));
            items.last().map(|value| value.id.to_string())
        } else {
            None
        };
        Ok(Page { items, next_cursor })
    }
}

impl SnapshotPort for Store {
    fn snapshot(&self, query: SnapshotQuery) -> Result<SnapshotRecord> {
        let record: String = self
            .read_db()?
            .query_row(
                "SELECT record FROM snapshots WHERE id=? AND collection_id=?",
                params![
                    query.snapshot_id.to_string(),
                    query.collection_id.to_string()
                ],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?
            .ok_or(Error::NotFound)?;
        serde_json::from_str(&record).map_err(storage)
    }
    fn snapshot_bytes(&self, query: SnapshotQuery) -> Result<Box<dyn Read + Send>> {
        let record = self.snapshot(query)?;
        Ok(Box::new(
            File::open(self.snapshot_payload_path(&record)?).map_err(storage)?,
        ))
    }

    fn snapshots(
        &self,
        collection_id: CollectionId,
        after: Option<SnapshotId>,
        limit: u16,
    ) -> Result<Page<SnapshotRecord>> {
        if !(1..=200).contains(&limit) {
            return Err(Error::Invalid("snapshot page limit must be 1..=200".into()));
        }
        let db = self.read_db()?;
        let tx = db.unchecked_transaction().map_err(storage)?;
        let cursor = after
            .map(|id| {
                tx.query_row(
                    "SELECT created_at,id FROM snapshots WHERE id=? AND collection_id=?",
                    params![id.to_string(), collection_id.to_string()],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
                )
                .optional()
                .map_err(storage)?
                .ok_or_else(|| Error::Invalid("invalid snapshot cursor".into()))
            })
            .transpose()?;
        let mut statement = tx
            .prepare(
                "SELECT record FROM snapshots WHERE collection_id=? AND (? IS NULL OR (created_at,id) < (?,?)) ORDER BY created_at DESC,id DESC LIMIT ?",
            )
            .map_err(storage)?;
        let rows = statement
            .query_map(
                params![
                    collection_id.to_string(),
                    cursor.as_ref().map(|value| value.0),
                    cursor.as_ref().map(|value| value.0),
                    cursor.as_ref().map(|value| value.1.as_str()),
                    i64::from(limit) + 1
                ],
                |row| row.get::<_, String>(0),
            )
            .map_err(storage)?;
        let mut items = rows
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(storage)?
            .into_iter()
            .map(|record| serde_json::from_str(&record).map_err(storage))
            .collect::<Result<Vec<SnapshotRecord>>>()?;
        let next_cursor = if items.len() > usize::from(limit) {
            items.truncate(usize::from(limit));
            items.last().map(|snapshot| snapshot.id.to_string())
        } else {
            None
        };
        Ok(Page { items, next_cursor })
    }

    fn active_game_snapshots(&self, collection_id: CollectionId) -> Result<Vec<SnapshotId>> {
        let db = self.read_db()?;
        let mut stmt=db.prepare("SELECT s.record FROM private.active_game_catalogs a JOIN snapshots s ON s.id=a.snapshot_id WHERE a.collection_id=?").map_err(storage)?;
        let records = stmt
            .query_map(params![collection_id.to_string()], |r| {
                r.get::<_, String>(0)
            })
            .map_err(storage)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(storage)?;
        let mut slots = std::collections::BTreeMap::new();
        for raw in records {
            let record: SnapshotRecord = serde_json::from_str(&raw).map_err(storage)?;
            let Some(slot) = collector_app::game_catalog_slot(&record)? else {
                continue;
            };
            let slot = (slot.system, slot.catalog, slot.byte_domain);
            slots.insert(slot, record.id);
        }
        if slots.len() > 128 {
            return Err(Error::Unavailable(
                "At most 128 game catalog slots may be active".into(),
            ));
        }
        let mut result: Vec<_> = slots.into_values().collect();
        result.sort();
        result.dedup();
        Ok(result)
    }
    fn active_snapshot(
        &self,
        collection_id: CollectionId,
        provider: &ModuleId,
    ) -> Result<Option<SnapshotId>> {
        let value: Option<String> = self
            .read_db()?
            .query_row(
                "SELECT snapshot_id FROM private.active_catalog_snapshots WHERE collection_id=? AND provider=?",
                params![collection_id.to_string(), provider.0],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?;
        value
            .map(|value| value.parse().map_err(storage))
            .transpose()
    }
}

impl Store {
    fn snapshot_response_page(
        &self,
        record: &SnapshotRecord,
        after: Option<SnapshotId>,
    ) -> Result<Vec<(SnapshotId, Option<String>)>> {
        let db = self.read_db()?;
        let mut statement=db.prepare("SELECT id,CASE WHEN length(record)<=2097152 THEN record ELSE NULL END FROM snapshots WHERE collection_id=?1 AND json_extract(record,'$.digest.hex')=?2 AND (json_extract(record,'$.acquisition_key')=?3 OR json_extract(record,'$.acquisition_key') IS NULL) AND (?4 IS NULL OR id>?4) ORDER BY id LIMIT 32").map_err(storage)?;
        statement
            .query_map(
                params![
                    record.collection_id.to_string(),
                    record.digest.hex,
                    record.acquisition_key,
                    after.map(|id| id.to_string())
                ],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .map_err(storage)?
            .map(|row| {
                let (id, raw) = row.map_err(storage)?;
                Ok((id.parse().map_err(storage)?, raw))
            })
            .collect()
    }
}

impl ProcessingPort for Store {
    fn ensure_snapshot_current(&self, item: ItemId, snapshot: SnapshotId) -> Result<()> {
        let db = self.read_db()?;
        let tx = db.unchecked_transaction().map_err(storage)?;
        let bound:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM private.snapshot_bindings b JOIN items i ON i.id=b.item_id WHERE b.snapshot_id=? AND b.item_id=? AND b.generation=COALESCE(json_extract(i.record,'$.lifecycle.generation'),0))",params![snapshot.to_string(),item.to_string()],|r|r.get(0)).map_err(storage)?;
        let historical:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM private.snapshot_bindings WHERE snapshot_id=? AND item_id=?)",params![snapshot.to_string(),item.to_string()],|r|r.get(0)).map_err(storage)?;
        if historical && !bound {
            Err(Error::Conflict)
        } else {
            Ok(())
        }
    }

    fn conversion_scratch(&self) -> Result<Box<dyn collector_app::ConversionScratch>> {
        crate::derivatives::scratch(self)
    }
    fn derivative_committed(&self, frozen: &collector_app::FrozenDerivativeJob) -> Result<bool> {
        self.derivative_is_committed(frozen)
    }
    fn publish_derivative(
        &self,
        claim: &JobClaim,
        frozen: &collector_app::FrozenDerivativeJob,
        validation: &collector_app::ConversionValidation,
        scratch: &mut dyn collector_app::ConversionScratch,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<()> {
        self.publish_music_derivative(claim, frozen, validation, scratch, checkpoint)
    }

    fn package_inventory(
        &self,
        collection: CollectionId,
        source: PackageScope,
    ) -> Result<PackageInventory> {
        self.package_inventory_record(collection, source)
    }
    fn recorded_source(
        &self,
        collection: CollectionId,
        source: PackageScope,
    ) -> Result<SourceFingerprint> {
        if let PackageScope::Representation(id) = source {
            let capture = capture_for_representation(&*self.read_db()?, collection, id)?;
            let representation = capture
                .representations
                .iter()
                .find(|v| v.id == id)
                .ok_or(Error::NotFound)?;
            return representation_fingerprint(representation);
        }
        let inventory = self.package_inventory_record(collection, source)?;
        let digests = match source {
            PackageScope::Import(id) => self
                .import_record(id)?
                .view
                .files
                .into_iter()
                .map(|file| file.digest.ok_or(Error::Conflict))
                .collect::<Result<Vec<_>>>()?,
            PackageScope::Representation(id) => {
                capture_for_representation(&*self.read_db()?, collection, id)?
                    .representations
                    .into_iter()
                    .find(|value| value.id == id)
                    .ok_or(Error::NotFound)?
                    .files
                    .into_iter()
                    .map(|file| file.digest)
                    .collect::<Vec<_>>()
            }
        };
        SourceFingerprint::calculate(
            source,
            inventory
                .files
                .into_iter()
                .zip(digests)
                .map(|(file, sha256)| PackageFileFingerprint {
                    id: file.id,
                    bytes: file.bytes,
                    sha256,
                })
                .collect(),
            None,
            std::collections::BTreeMap::new(),
        )
    }
    fn validated_fingerprint_file(
        &self,
        collection: CollectionId,
        source: PackageScope,
        file: &PackageFileFingerprint,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Box<dyn collector_app::MediaReader>> {
        self.stage_fingerprint_file(collection, source, file, checkpoint)
    }
    fn fingerprint_cache(&self, key: &str) -> Result<Option<RawJson>> {
        self.read_fingerprint_cache(key)
    }
    fn cache_fingerprint(&self, key: &str, value: &RawJson) -> Result<()> {
        self.write_fingerprint_cache(key, value)
    }
    fn package_file(
        &self,
        collection: CollectionId,
        source: PackageScope,
        file: PackageFileId,
    ) -> Result<Box<dyn collector_app::MediaReader>> {
        self.package_file_record(collection, source, file)
    }
    fn save_provisional_observation(
        &self,
        import: ImportId,
        job: JobId,
        record: &ProcessingObservation,
    ) -> Result<()> {
        record.validate()?;
        if record.source_fingerprint.source != PackageScope::Import(import) {
            return Err(Error::Invalid(
                "provisional observation is not Import-scoped".into(),
            ));
        }
        let value = serde_json::to_string(record).map_err(storage)?;
        let db = lock(&self.db)?;
        let existing: Option<String> = db.query_row("SELECT record FROM private.provisional_processing_observations WHERE observation_id=?",[record.id.to_string()],|row|row.get(0)).optional().map_err(storage)?;
        if existing.as_ref().is_some_and(|existing| existing != &value) {
            return Err(Error::Storage(
                "immutable provisional observation conflicts".into(),
            ));
        }
        db.execute("INSERT OR IGNORE INTO private.provisional_processing_observations(observation_id,import_id,job_id,record) VALUES(?,?,?,?)",params![record.id.to_string(),import.to_string(),job.to_string(),value]).map_err(storage)?;
        Ok(())
    }
    fn provisional_observations(&self, import: ImportId) -> Result<Vec<ProcessingObservation>> {
        let db = lock(&self.db)?;
        let mut statement=db.prepare("SELECT record FROM private.provisional_processing_observations WHERE import_id=? ORDER BY observation_id").map_err(storage)?;
        let rows = statement
            .query_map([import.to_string()], |row| row.get::<_, String>(0))
            .map_err(storage)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(storage)?
            .into_iter()
            .map(|value| serde_json::from_str(&value).map_err(storage))
            .collect()
    }
    fn publish_processing_record(
        &self,
        claim: &JobClaim,
        record: PortableProcessingRecord,
    ) -> Result<()> {
        let _writer = lock(&self.writer)?;
        self.validate_publication_claim(claim, record.observation.collection_id)?;
        let mut cancelled = || self.cancellation_requested_record(claim.id, &claim.claim_token);
        self.publish_processing_record_under_writer(claim.id, record, &mut cancelled)
    }
    fn publish_snapshot(
        &self,
        claim: &JobClaim,
        record: SnapshotRecord,
        reader: &mut dyn Read,
        cancelled: &mut dyn FnMut() -> Result<bool>,
    ) -> Result<SnapshotId> {
        record.validate()?;
        self.validate_publication_claim(claim, record.collection_id)?;
        if cancelled()? {
            return Err(Error::JobCancelled);
        }
        if let Ok(existing) = self.snapshot(SnapshotQuery {
            collection_id: record.collection_id,
            snapshot_id: record.id,
        }) {
            return if serde_json::to_value(existing).map_err(storage)?
                == serde_json::to_value(&record).map_err(storage)?
            {
                Ok(record.id)
            } else {
                Err(Error::Storage(
                    "immutable snapshot identity conflicts".into(),
                ))
            };
        }
        let job = claim.id;
        self.validate_publication_claim(claim, record.collection_id)?;
        let mut guarded = || {
            Ok(self.cancellation_requested_record(claim.id, &claim.claim_token)? || cancelled()?)
        };
        let cancelled: &mut dyn FnMut() -> Result<bool> = &mut guarded;
        // Drain potentially network-backed input before taking the archive writer.
        // The journal publisher reads only this local bounded spool and verifies it.
        let mut spool = tempfile::tempfile_in(&self.state).map_err(storage)?;
        let mut length = 0_u64;
        let mut buffer = vec![0; STREAM_CHUNK];
        loop {
            if cancelled()? {
                return Err(Error::JobCancelled);
            }
            let count = reader.read(&mut buffer).map_err(storage)?;
            if count == 0 {
                break;
            }
            length = length
                .checked_add(count as u64)
                .ok_or_else(|| Error::Invalid("snapshot length overflow".into()))?;
            if length > record.bytes.0 {
                return Err(Error::Invalid("snapshot exceeds declared length".into()));
            }
            spool.write_all(&buffer[..count]).map_err(storage)?;
        }
        if length != record.bytes.0 {
            return Err(Error::Invalid("snapshot length mismatch".into()));
        }
        spool.rewind().map_err(storage)?;
        let _writer = lock(&self.writer)?;
        self.validate_publication_claim(claim, record.collection_id)?;
        if cancelled()? {
            return Err(Error::JobCancelled);
        }
        if record.acquisition_key.is_some()
            && collector_app::reuses_equivalent_provider_responses(&record.provider)
        {
            let response_key = collector_app::snapshot_response_key(&record)?;
            let mut after = None;
            let mut retained: Option<SnapshotRecord> = None;
            let mut references = Default::default();
            loop {
                if cancelled()? {
                    return Err(Error::JobCancelled);
                }
                let candidates = self.snapshot_response_page(&record, after)?;
                if candidates.is_empty() {
                    break;
                }
                after = candidates.last().map(|row| row.0);
                for (_, raw) in candidates {
                    if cancelled()? {
                        return Err(Error::JobCancelled);
                    }
                    let Some(raw) = raw else {
                        continue;
                    };
                    let old: SnapshotRecord = serde_json::from_str(&raw).map_err(storage)?;
                    if old.provider != record.provider {
                        continue;
                    }
                    let value: serde_json::Value = serde_json::from_str(&raw).map_err(storage)?;
                    if serde_json::to_value(&old).map_err(storage)? != value {
                        continue;
                    }
                    let mut comparison = old.clone();
                    if comparison.acquisition_key.is_none() {
                        comparison.acquisition_key =
                            self.legacy_snapshot_key_checked(old.id, cancelled, &mut references)?;
                    }
                    if comparison.acquisition_key != record.acquisition_key {
                        continue;
                    }
                    if collector_app::snapshot_response_key(&comparison)? == response_key
                        && retained.as_ref().is_none_or(|best| {
                            (old.created_at, old.id) < (best.created_at, best.id)
                        })
                    {
                        retained = Some(old);
                    }
                }
            }
            if let Some(old) = retained {
                // Validate both consumed download and retained bytes before reuse.
                let (retained_bytes, digest) = crate::files::hash_file_checked(
                    &self.snapshot_payload_path(&old)?,
                    old.bytes.0,
                    &mut || {
                        if cancelled()? {
                            Err(Error::JobCancelled)
                        } else {
                            Ok(())
                        }
                    },
                )?;
                if retained_bytes != old.bytes {
                    return Err(Error::Conflict);
                }
                let mut hash = Sha256::new();
                let mut chunk = vec![0; STREAM_CHUNK];
                loop {
                    if cancelled()? {
                        return Err(Error::JobCancelled);
                    }
                    let n = spool.read(&mut chunk).map_err(storage)?;
                    if n == 0 {
                        break;
                    }
                    hash.update(&chunk[..n]);
                }
                if hex::encode(hash.finalize()) != record.digest.hex || digest != record.digest {
                    return Err(Error::Conflict);
                }
                let _gate = lock(&self.job_publication_gate)?;
                if cancelled()? {
                    return Err(Error::JobCancelled);
                }
                let mut db = lock(&self.db)?;
                let tx = db
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(storage)?;
                if tx.execute("UPDATE private.jobs SET phase='revision_committed' WHERE id=? AND claim_token=? AND state='running' AND cancellation_requested=0",params![claim.id.to_string(),claim.claim_token]).map_err(storage)?!=1 {return Err(Error::JobCancelled);}
                tx.execute("UPDATE private.processing_jobs SET output_references=?,checkpoint='snapshot_committed' WHERE job_id=?",params![serde_json::json!([old.id]).to_string(),claim.id.to_string()]).map_err(storage)?;
                tx.commit().map_err(storage)?;
                return Ok(old.id);
            }
        }
        let txid = TransactionId(job.0);
        let result = self.publish_v4(
            V4Target {
                transaction_id: txid,
                collection_id: record.collection_id,
                kind: "snapshot",
                id: record.id.to_string(),
                revision: Revision(1),
            },
            &record,
            Some((&mut spool, record.bytes.0, &record.digest)),
            cancelled,
        );
        let path = match result {
            Ok(path) => path.unwrap(),
            Err(error) => {
                let journals = publication::PublicationJournalStore::new(&self.archive);
                if journals
                    .phase(txid)?
                    .is_some_and(|phase| phase < publication::PublicationPhase::RevisionCommitted)
                {
                    journals.abort(txid)?;
                }
                return Err(error);
            }
        };
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        tx.execute("INSERT INTO snapshots(id,collection_id,record,payload_path,created_at) VALUES(?,?,?,?,?) ON CONFLICT(id) DO NOTHING",params![record.id.to_string(),record.collection_id.to_string(),serde_json::to_string(&record).map_err(storage)?,path,record.created_at.timestamp()]).map_err(storage)?;
        tx.execute("UPDATE private.processing_jobs SET output_references=?,checkpoint='snapshot_committed' WHERE job_id=?",params![serde_json::to_string(&vec![record.id]).map_err(storage)?,job.to_string()]).map_err(storage)?;
        tx.commit().map_err(storage)?;
        drop(db);
        finish_v3_publication(self, txid)?;
        Ok(record.id)
    }
    fn processing_record(&self, id: ObservationId) -> Result<PortableProcessingRecord> {
        let value: String = lock(&self.db)?
            .query_row(
                "SELECT record FROM processing_observations WHERE id=?",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?
            .ok_or(Error::NotFound)?;
        serde_json::from_str(&value).map_err(storage)
    }
    fn recipe(&self, id: RecipeId) -> Result<ConversionRecipe> {
        let db = lock(&self.db)?;
        projected_record(&db, "conversion_recipes", &id.to_string())
    }
    fn discard_unlisted_derivatives(&self, capture: CaptureId) -> Result<u64> {
        self.discard_unlisted_derivative_payloads(capture)
    }
    fn publish_recipe(
        &self,
        job: JobId,
        collection: CollectionId,
        recipe: ConversionRecipe,
    ) -> Result<()> {
        recipe.validate()?;
        if !matches!(
            recipe.source_fingerprint.source,
            PackageScope::Representation(_)
        ) {
            return Err(Error::Invalid(
                "portable recipe requires a Representation source".into(),
            ));
        }
        let _writer = lock(&self.writer)?;
        match self.recipe(recipe.id) {
            Ok(existing) => {
                return if serde_json::to_value(existing).map_err(storage)?
                    == serde_json::to_value(&recipe).map_err(storage)?
                {
                    Ok(())
                } else {
                    Err(Error::Conflict)
                };
            }
            Err(Error::NotFound) => {}
            Err(error) => return Err(error),
        }
        self.package_inventory_record(collection, recipe.source_fingerprint.source)?;
        let mut never = || Ok(false);
        let txid = TransactionId(job.0);
        self.publish_v4(
            V4Target {
                transaction_id: txid,
                collection_id: collection,
                kind: "conversion_recipe",
                id: recipe.id.to_string(),
                revision: Revision(1),
            },
            &recipe,
            None,
            &mut never,
        )?;
        lock(&self.db)?.execute("INSERT INTO conversion_recipes(id,collection_id,record) VALUES(?,?,?) ON CONFLICT(id) DO NOTHING",params![recipe.id.to_string(),collection.to_string(),serde_json::to_string(&recipe).map_err(storage)?]).map_err(storage)?;
        finish_v3_publication(self, txid)
    }
    fn publish_metadata_authority(
        &self,
        transaction: TransactionId,
        record: MetadataAuthorityRecord,
        context: Option<collector_app::ItemEffectContext>,
    ) -> Result<()> {
        self.publish_metadata_record(transaction, record, None, context, None)
    }
    fn publish_metadata_for_job(
        &self,
        claim: &JobClaim,
        record: MetadataAuthorityRecord,
    ) -> Result<()> {
        self.publish_metadata_record(TransactionId::new(), record, Some(claim), None, None)
    }

    fn metadata_authority(
        &self,
        collection: CollectionId,
        item: collector_core::ItemId,
    ) -> Result<Option<MetadataAuthorityRecord>> {
        let record = self
            .read_db()?
            .query_row(
                "SELECT record FROM metadata_authorities WHERE id=? AND collection_id=?",
                params![item.to_string(), collection.to_string()],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(storage)?;
        record
            .map(|value| serde_json::from_str(&value).map_err(storage))
            .transpose()
    }

    fn metadata_refresh_observed(
        &self,
        collection: CollectionId,
        item: collector_core::ItemId,
        observation: collector_core::ObservationId,
    ) -> Result<bool> {
        self.read_db()?.query_row("SELECT EXISTS(SELECT 1 FROM metadata_refresh_ids WHERE id=? AND collection_id=? AND item_id=?)", params![observation.to_string(), collection.to_string(), item.to_string()], |row| row.get(0)).map_err(storage)
    }

    fn last_metadata_refresh_no_match(
        &self,
        collection: CollectionId,
        item: collector_core::ItemId,
    ) -> Result<bool> {
        crate::library_care::last_refresh_no_match(&*self.read_db()?, collection, item)
    }

    fn publish_metadata_maintenance(
        &self,
        user: UserId,
        record: MetadataAuthorityRecord,
    ) -> Result<()> {
        self.publish_metadata_record(TransactionId::new(), record, None, None, Some(user))
    }

    fn metadata_maintenance_candidates(
        &self,
        after: Option<ItemId>,
        limit: u16,
    ) -> Result<Vec<collector_app::MetadataMaintenanceCandidate>> {
        if !(1..=200).contains(&limit) {
            return Err(Error::Invalid(
                "Use a 1–200 metadata maintenance page.".into(),
            ));
        }
        let db = self.read_db()?;
        let mut statement = db
            .prepare(
                "SELECT m.id,
            (SELECT MIN(g.user_id) FROM private.grants g JOIN private.users u ON u.id=g.user_id
             WHERE g.collection_id=m.collection_id AND g.role>=1 AND u.enabled=1)
            FROM metadata_authorities m JOIN items i ON i.id=m.id
            WHERE i.deleted=0 AND json_extract(i.record,'$.domain.module')='org.junk.music'
            AND (?1 IS NULL OR m.id>?1) AND EXISTS(
              SELECT 1 FROM private.grants g JOIN private.users u ON u.id=g.user_id
              WHERE g.collection_id=m.collection_id AND g.role>=1 AND u.enabled=1)
            ORDER BY m.id LIMIT ?2",
            )
            .map_err(storage)?;
        statement
            .query_map(params![after.map(|id| id.to_string()), limit], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(storage)?
            .map(|row| {
                let (item, user) = row.map_err(storage)?;
                Ok(collector_app::MetadataMaintenanceCandidate {
                    item_id: item.parse().map_err(storage)?,
                    user_id: user.parse().map_err(storage)?,
                })
            })
            .collect()
    }

    fn metadata_candidates(
        &self,
        collection: CollectionId,
        item: collector_core::ItemId,
    ) -> Result<Vec<collector_core::MetadataCandidateObservation>> {
        let db = self.read_db()?;
        let mut statement = db
            .prepare(
                "SELECT record FROM metadata_candidates WHERE collection_id=? AND item_id=? ORDER BY candidate_key LIMIT 4097",
            )
            .map_err(storage)?;
        let rows = statement
            .query_map(params![collection.to_string(), item.to_string()], |row| {
                row.get::<_, String>(0)
            })
            .map_err(storage)?;
        let rows = rows
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(storage)?;
        drop(statement);
        drop(db);
        rows.into_iter()
            .map(|value| serde_json::from_str(&value).map_err(storage))
            .collect()
    }
}

pub(crate) fn project_effective_metadata_search(
    tx: &rusqlite::Connection,
    record: &MetadataAuthorityRecord,
) -> Result<()> {
    let raw: String = tx
        .query_row(
            "SELECT record FROM items WHERE id=?",
            [record.item_id.to_string()],
            |row| row.get(0),
        )
        .map_err(storage)?;
    let item: collector_core::Item = serde_json::from_str(&raw).map_err(storage)?;
    let mut statement = tx.prepare("SELECT record FROM metadata_candidates WHERE collection_id=? AND item_id=? ORDER BY candidate_key LIMIT 4097").map_err(storage)?;
    let rows = statement
        .query_map(
            params![record.collection_id.to_string(), record.item_id.to_string()],
            |row| row.get::<_, String>(0),
        )
        .map_err(storage)?;
    let candidates = rows
        .map(|row| serde_json::from_str(&row.map_err(storage)?).map_err(storage))
        .collect::<Result<Vec<_>>>()?;
    let display = collector_app::resolve_record_metadata(&item, record, &candidates)?;
    let artist = collector_app::music_search_artist_override(&item, record)?;
    let domain_overrides = record.authority.domain_overrides.as_ref();
    music_credits::project(
        tx,
        &item,
        Some(&display),
        &candidates,
        artist.as_deref(),
        domain_overrides,
    )?;
    music_search::project(tx, &item, Some(&display), &candidates, artist.as_deref())?;
    let extra_search = collector_app::music_search_extra_text_with_discogs(
        &item,
        Some(&display),
        &candidates,
        domain_overrides,
    );
    let platform = display
        .domain_fields
        .get("platform")
        .map(|value| value.value.clone())
        .unwrap_or_else(|| collector_app::browse_sort_fields(&item).1);
    tx.execute(
        "UPDATE items SET title_key=?,platform_key=? WHERE id=?",
        params![
            display.title.value.to_lowercase(),
            if platform.is_empty() {
                "\u{10ffff}".to_owned()
            } else {
                platform.to_lowercase()
            },
            item.id.to_string()
        ],
    )
    .map_err(storage)?;
    tx.execute(
        "DELETE FROM search WHERE id=?",
        [record.item_id.to_string()],
    )
    .map_err(storage)?;
    tx.execute(
        "INSERT INTO search VALUES (?,?,?)",
        params![
            item.id.to_string(),
            display.title.value,
            format!(
                "{} {} {} {}",
                display
                    .subtitle
                    .as_ref()
                    .map(|value| value.value.as_str())
                    .unwrap_or(""),
                collector_app::browse_sort_fields(&item).0,
                platform,
                extra_search
            )
        ],
    )
    .map_err(storage)?;
    library_care::project_health(tx, &item)
}

fn read_group(row: &rusqlite::Row<'_>) -> rusqlite::Result<(String, i64, i64, u64)> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
}
fn parse_group(
    (raw, first, last, occurrences): (String, i64, i64, u64),
) -> Result<collector_app::ProcessingResultGroup> {
    let record: PortableProcessingRecord = serde_json::from_str(&raw).map_err(storage)?;
    Ok(collector_app::ProcessingResultGroup {
        observation: record.observation,
        first_checked_at: chrono::DateTime::from_timestamp_millis(first)
            .ok_or_else(|| Error::Storage("Invalid check date".into()))?,
        last_checked_at: chrono::DateTime::from_timestamp_millis(last)
            .ok_or_else(|| Error::Storage("Invalid check date".into()))?,
        occurrences,
    })
}

impl Store {
    fn validate_publication_claim(&self, claim: &JobClaim, collection: CollectionId) -> Result<()> {
        let record = self.job_record(claim.id, claim.user_id)?;
        if claim.collection_id != Some(collection)
            || record.collection_id != claim.collection_id
            || record.item_id != claim.item_id
            || record.attempt != claim.attempt
            || record.kind != claim.kind
        {
            return Err(Error::Conflict);
        }
        if let Some(collector_app::FrozenJobInput::AccurateRip(frozen)) = &claim.frozen_input {
            let item = self.item(frozen.item_id)?;
            if item.deleted || item.lifecycle.generation != frozen.generation {
                return Err(Error::Conflict);
            }
            for source in &frozen.sources {
                if self.collection(collection)?.binding != source.collection_binding
                    || self.recorded_source(collection, source.source)? != source.source_fingerprint
                    || !item
                        .captures
                        .iter()
                        .filter(|c| c.association.item_id == Some(item.id))
                        .flat_map(|c| &c.representations)
                        .any(|r| PackageScope::Representation(r.id) == source.source)
                {
                    return Err(Error::Conflict);
                }
            }
            self.validate_item_effect(
                collector_app::ItemEffectContext {
                    item_id: item.id,
                    generation: frozen.generation,
                    source: collector_app::ItemEffectSource::Job {
                        id: claim.id,
                        claim: claim.claim_token.parse().map_err(storage)?,
                    },
                },
                collection,
            )?;
            let allowed:bool=lock(&self.db)?.query_row("SELECT EXISTS(SELECT 1 FROM private.users u JOIN private.grants g ON g.user_id=u.id WHERE u.id=? AND u.enabled=1 AND g.collection_id=? AND g.role>=1)",params![claim.user_id.to_string(),collection.to_string()],|r|r.get(0)).map_err(storage)?;
            if !allowed {
                return Err(Error::Forbidden);
            }
        }
        if let Some(collector_app::FrozenJobInput::GameIdentification(frozen)) = &claim.frozen_input
        {
            let item = self.item(frozen.item_id)?;
            if item.deleted
                || self.collection(collection)?.binding != frozen.processing.collection_binding
                || item.lifecycle.generation != frozen.generation
                || self.recorded_source(collection, frozen.processing.source)?
                    != frozen.processing.source_fingerprint
                || self.active_game_snapshots(collection)? != frozen.snapshots
            {
                return Err(Error::Conflict);
            }
            self.validate_item_effect(
                collector_app::ItemEffectContext {
                    item_id: frozen.item_id,
                    generation: frozen.generation,
                    source: collector_app::ItemEffectSource::Job {
                        id: claim.id,
                        claim: claim.claim_token.parse().map_err(storage)?,
                    },
                },
                collection,
            )?;
            let allowed: bool = lock(&self.db)?.query_row("SELECT EXISTS(SELECT 1 FROM private.users u JOIN private.grants g ON g.user_id=u.id WHERE u.id=? AND u.enabled=1 AND g.collection_id=? AND g.role>=1)", params![claim.user_id.to_string(),collection.to_string()],|r|r.get(0)).map_err(storage)?;
            if !allowed {
                return Err(Error::Forbidden);
            }
        }
        if self.cancellation_requested_record(claim.id, &claim.claim_token)? {
            return Err(Error::JobCancelled);
        }
        Ok(())
    }
}

impl Store {
    fn validate_metadata_maintenance(
        &self,
        user: UserId,
        record: &MetadataAuthorityRecord,
    ) -> Result<()> {
        let db = lock(&self.db)?;
        let allowed: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM private.users u JOIN private.grants g ON g.user_id=u.id WHERE u.id=? AND u.enabled=1 AND g.collection_id=? AND g.role>=1)",
            params![user.to_string(), record.collection_id.to_string()], |row| row.get(0)).map_err(storage)?;
        if !allowed {
            return Err(Error::Forbidden);
        }
        if !crate::album_grouping::item_work_idle(&db, &[record.item_id])? {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    fn publish_metadata_record(
        &self,
        transaction: TransactionId,
        record: MetadataAuthorityRecord,
        claim: Option<&JobClaim>,
        context: Option<collector_app::ItemEffectContext>,
        maintenance_user: Option<UserId>,
    ) -> Result<()> {
        record.validate()?;
        if self.item(record.item_id)?.collection_id != record.collection_id {
            return Err(Error::NotFound);
        }
        let _writer = lock(&self.writer)?;
        self.catch_up_metadata_authority_under_writer(record.collection_id, record.item_id)?;
        if let Some(user) = maintenance_user {
            self.validate_metadata_maintenance(user, &record)?;
        }
        if let Some(claim) = claim {
            self.validate_publication_claim(claim, record.collection_id)?;
            self.ensure_job_continues(claim.id, Some(&claim.claim_token))?;
        }
        if let Some(context) = context {
            self.validate_item_effect(context, record.collection_id)?;
        }
        let current = lock(&self.db)?
            .query_row(
                "SELECT revision FROM metadata_authorities WHERE id=?",
                [record.item_id.to_string()],
                |row| row.get::<_, u64>(0),
            )
            .optional()
            .map_err(storage)?
            .unwrap_or(0);
        if record.revision.0 != current.saturating_add(1) {
            return Err(Error::Conflict);
        }
        let item = self.item(record.item_id)?;
        if item.deleted
            || record.inventory.as_ref().is_some_and(|baseline| {
                baseline.revision != item.revision
                    || baseline.title != item.title
                    || baseline.subtitle != item.subtitle
                    || baseline.domain.as_ref().is_some_and(|domain| {
                        domain.module != item.domain.module
                            || domain.schema_version != item.domain.schema_version
                            || domain.payload != item.domain.payload
                    })
            })
        {
            return Err(Error::Conflict);
        }
        let mut candidates = self.metadata_candidates(record.collection_id, record.item_id)?;
        collector_app::merge_metadata_candidates(
            &mut candidates,
            record
                .observations
                .iter()
                .flat_map(|observation| &observation.candidates),
        )?;
        if !record.observations.is_empty() {
            let db = lock(&self.db)?;
            let mut statement = db
                .prepare(
                    "SELECT record FROM metadata_refreshes WHERE collection_id=? AND item_id=?",
                )
                .map_err(storage)?;
            let rows = statement
                .query_map(
                    params![record.collection_id.to_string(), record.item_id.to_string()],
                    |row| row.get::<_, String>(0),
                )
                .map_err(storage)?;
            for raw in rows {
                let historical: collector_core::MetadataRefreshObservation =
                    serde_json::from_str(&raw.map_err(storage)?).map_err(storage)?;
                for prior in &historical.candidates {
                    if record
                        .observations
                        .iter()
                        .flat_map(|observation| &observation.candidates)
                        .any(|incoming| incoming.identity == prior.identity && incoming != prior)
                    {
                        return Err(Error::Conflict);
                    }
                }
            }
        }
        record.validate_display(&candidates)?;
        for observation in &record.observations {
            let existing: Option<(String, String, String)> = lock(&self.db)?
                .query_row(
                    "SELECT collection_id,item_id,record FROM metadata_refreshes WHERE id=?",
                    [observation.id.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()
                .map_err(storage)?;
            if let Some((collection, item, raw)) = existing {
                let old: collector_core::MetadataRefreshObservation =
                    serde_json::from_str(&raw).map_err(storage)?;
                if collection != record.collection_id.to_string()
                    || item != record.item_id.to_string()
                    || old != *observation
                {
                    return Err(Error::Conflict);
                }
            }
        }
        let mut guarded = || {
            if let Some(user) = maintenance_user {
                self.validate_metadata_maintenance(user, &record)?;
            }
            if let Some(context) = context {
                self.validate_item_effect(context, record.collection_id)?;
            }
            if let Some(claim) = claim {
                self.validate_publication_claim(claim, record.collection_id)?;
                let db = lock(&self.db)?;
                let allowed:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM private.users u JOIN private.grants g ON g.user_id=u.id WHERE u.id=? AND u.enabled=1 AND g.collection_id=? AND g.role>=1)",params![claim.user_id.to_string(),record.collection_id.to_string()],|row|row.get(0)).map_err(storage)?;
                if !allowed {
                    return Err(Error::Forbidden);
                }
                drop(db);
                if let Some(collector_app::FrozenJobInput::MetadataResolution(frozen)) =
                    &claim.frozen_input
                {
                    self.validate_item_effect(
                        collector_app::ItemEffectContext {
                            item_id: frozen.item_id,
                            generation: frozen.generation,
                            source: collector_app::ItemEffectSource::Job {
                                id: claim.id,
                                claim: claim.claim_token.parse().map_err(storage)?,
                            },
                        },
                        record.collection_id,
                    )?;
                }
                return self.cancellation_requested_record(claim.id, &claim.claim_token);
            }
            Ok(false)
        };
        self.with_command_result(&record)?.publish_v4(
            V4Target {
                transaction_id: transaction,
                collection_id: record.collection_id,
                kind: "metadata_authority",
                id: record.item_id.to_string(),
                revision: record.revision,
            },
            &record,
            None,
            &mut guarded,
        )?;
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        project_authority_revision(&tx, &record, &candidates)?;

        tx.commit().map_err(storage)?;
        drop(db);
        finish_v3_publication(self, transaction)
    }

    /// The same as `catch_up_item_projection_under_writer`, for an entry's
    /// metadata choices: a save that failed after moving its revision folder
    /// into place leaves the catalog row one revision behind, and the next
    /// save would otherwise stage that same revision number again with
    /// different bytes and have its move refused. Every metadata save and
    /// album grouping runs this first, so a caller holding the older revision
    /// gets an ordinary Conflict instead. Only folder names are read unless the catalog is
    /// behind. The caller holds the archive writer.
    pub(crate) fn catch_up_metadata_authority_under_writer(
        &self,
        collection_id: CollectionId,
        item: collector_core::ItemId,
    ) -> Result<()> {
        let (projected, collection) = {
            let db = lock(&self.db)?;
            let projected = db
                .query_row(
                    "SELECT revision FROM metadata_authorities WHERE id=?",
                    [item.to_string()],
                    |row| row.get::<_, u64>(0),
                )
                .optional()
                .map_err(storage)?
                .unwrap_or(0);
            (
                projected,
                collection_path(&db, &self.archive, collection_id)?,
            )
        };
        let revisions = collection
            .join("metadata_authorities")
            .join(item.to_string())
            .join("revisions");
        let Some(latest) = newer_revision(&revisions, projected)? else {
            return Ok(());
        };
        let record: MetadataAuthorityRecord =
            read_v4(&latest, collection_id, "metadata_authority")?;
        record.validate()?;
        if record.item_id != item || record.collection_id != collection_id {
            return Err(Error::Storage(
                "metadata authority revision identity mismatch".into(),
            ));
        }
        let mut candidates = self.metadata_candidates(collection_id, item)?;
        collector_app::merge_metadata_candidates(
            &mut candidates,
            record
                .observations
                .iter()
                .flat_map(|observation| &observation.candidates),
        )?;
        let published = ["record.v4.json", "manifest.v4.toml"]
            .into_iter()
            .map(|file| relative(&self.archive, &latest.join(file)))
            .collect::<Result<Vec<_>>>()?;
        let checkpoint = index_checkpoint::PublishedCheckpoint::observe(&self.archive, &published)?;
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        project_authority_revision(&tx, &record, &candidates)?;
        checkpoint.apply(&tx)?;
        tx.commit().map_err(storage)?;
        tracing::info!(item = %item, revision = record.revision.0, "caught up a metadata revision published before a failure");
        Ok(())
    }
}

pub(crate) fn project_authority_revision(
    tx: &rusqlite::Transaction<'_>,
    record: &MetadataAuthorityRecord,
    candidates: &[MetadataCandidateObservation],
) -> Result<()> {
    for observation in &record.observations {
        tx.execute("INSERT OR IGNORE INTO metadata_refreshes(id,collection_id,item_id,record) VALUES(?,?,?,?)", params![observation.id.to_string(),record.collection_id.to_string(),record.item_id.to_string(),serde_json::to_string(observation).map_err(storage)?]).map_err(storage)?;
        tx.execute(
            "INSERT OR IGNORE INTO metadata_refresh_ids(id,collection_id,item_id) VALUES(?,?,?)",
            params![
                observation.id.to_string(),
                record.collection_id.to_string(),
                record.item_id.to_string()
            ],
        )
        .map_err(storage)?;
    }
    for candidate in candidates {
        project_metadata_candidate(tx, record.collection_id, record.item_id, candidate)?;
    }
    for observation in &record.observations {
        for candidate in &observation.candidates {
            project_metadata_candidate(tx, record.collection_id, record.item_id, candidate)?;
        }
    }
    tx.execute("INSERT INTO metadata_authorities(id,collection_id,revision,record) VALUES(?,?,?,?) ON CONFLICT(id) DO UPDATE SET revision=excluded.revision,record=excluded.record",params![record.item_id.to_string(),record.collection_id.to_string(),record.revision.0,serde_json::to_string(&record).map_err(storage)?]).map_err(storage)?;
    prune_stale_metadata_candidates(tx, record)?;
    prune_stale_metadata_refreshes(tx, record.collection_id, record.item_id)?;
    project_effective_metadata_search(tx, record)?;

    Ok(())
}

/// Remove unreferenced older versions of a `(provider, provider_record_id)`
/// from `metadata_candidates`, keeping every identity referenced by the
/// authority or current set, and at most the newest unpinned version when a
/// `(provider, provider_record_id)` has no pinned version. This is idempotent
/// so live projection and full archive rebuild produce the exact same set.
fn prune_stale_metadata_candidates(
    tx: &rusqlite::Transaction<'_>,
    record: &MetadataAuthorityRecord,
) -> Result<()> {
    let mut pinned = std::collections::BTreeSet::new();
    let mut pinned_records = std::collections::BTreeSet::new();
    for id in record
        .authority
        .selected_candidate
        .iter()
        .chain(record.authority.automatic_candidate.iter())
        .chain(record.display.as_ref().and_then(|d| d.candidate.as_ref()))
        .chain(record.current_candidates.iter().flatten())
    {
        pinned.insert(serde_json::to_string(id).map_err(storage)?);
        pinned_records.insert((id.provider.0.clone(), id.provider_record_id.clone()));
    }
    for candidate in record.observations.iter().flat_map(|obs| &obs.candidates) {
        pinned.insert(serde_json::to_string(&candidate.identity).map_err(storage)?);
        pinned_records.insert((
            candidate.identity.provider.0.clone(),
            candidate.identity.provider_record_id.clone(),
        ));
    }
    let mut statement = tx
        .prepare(
            "SELECT rowid,candidate_key,record FROM metadata_candidates WHERE collection_id=? AND item_id=?",
        )
        .map_err(storage)?;
    let rows = statement
        .query_map(
            params![record.collection_id.to_string(), record.item_id.to_string()],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    drop(statement);
    let mut unpinned_by_record: std::collections::BTreeMap<(String, String), Vec<_>> =
        std::collections::BTreeMap::new();
    for (rowid, key, raw) in rows {
        if pinned.contains(&key) {
            continue;
        }
        if let Ok(candidate) = serde_json::from_str::<MetadataCandidateObservation>(&raw) {
            let record_key = (
                candidate.identity.provider.0,
                candidate.identity.provider_record_id,
            );
            if pinned_records.contains(&record_key) {
                tx.execute(
                    "DELETE FROM metadata_candidates WHERE item_id=? AND candidate_key=?",
                    params![record.item_id.to_string(), key],
                )
                .map_err(storage)?;
            } else {
                unpinned_by_record.entry(record_key).or_default().push((
                    rowid,
                    candidate
                        .identity
                        .provider_record_version
                        .unwrap_or_default(),
                    key,
                ));
            }
        }
    }
    for mut versions in unpinned_by_record.into_values() {
        if versions.len() <= 1 {
            continue;
        }
        versions.sort();
        // Keep the single newest version (last after ascending sort); delete older ones.
        versions.pop();
        for (_, _, key) in versions {
            tx.execute(
                "DELETE FROM metadata_candidates WHERE item_id=? AND candidate_key=?",
                params![record.item_id.to_string(), key],
            )
            .map_err(storage)?;
        }
    }
    Ok(())
}

/// Keep only the latest refresh row per item (plus the latest MusicBrainz
/// refresh row if the newest refresh was from another provider) so
/// `metadata_refreshes` does not grow unboundedly across repeated lookups.
fn prune_stale_metadata_refreshes(
    tx: &rusqlite::Transaction<'_>,
    collection_id: CollectionId,
    item_id: ItemId,
) -> Result<()> {
    let mut statement = tx
        .prepare(
            "SELECT rowid,id,record FROM metadata_refreshes WHERE collection_id=? AND item_id=?",
        )
        .map_err(storage)?;
    let mut rows = statement
        .query_map(
            params![collection_id.to_string(), item_id.to_string()],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    drop(statement);
    if rows.len() <= 1 {
        return Ok(());
    }
    let mut parsed: Vec<_> = rows
        .drain(..)
        .map(|(rowid, id, raw)| {
            let obs = serde_json::from_str::<collector_core::MetadataRefreshObservation>(&raw).ok();
            let observed_at = obs.as_ref().map(|o| o.observed_at);
            let has_mb = obs.is_some_and(|o| {
                o.candidates
                    .iter()
                    .any(|c| c.identity.provider.0 == "org.junk.providers.musicbrainz")
            });
            (observed_at, rowid, id, has_mb)
        })
        .collect();
    // Sort newest first using parsed chronological timestamps (not RFC3339 text order).
    parsed.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let mut keep = std::collections::BTreeSet::new();
    let mut kept_musicbrainz = false;
    for (index, (_, _, id, has_mb)) in parsed.iter().enumerate() {
        if index == 0 {
            keep.insert(id.as_str());
            if *has_mb {
                kept_musicbrainz = true;
            }
        } else if !kept_musicbrainz && *has_mb {
            keep.insert(id.as_str());
            kept_musicbrainz = true;
        }
    }
    for (_, _, id, _) in &parsed {
        if !keep.contains(id.as_str()) {
            tx.execute("DELETE FROM metadata_refreshes WHERE id=?", [id])
                .map_err(storage)?;
        }
    }
    Ok(())
}

impl Store {
    /// Sync a content-addressed private spool before committing its Job reference.
    pub fn stage_uploaded_catalog(&self, bytes: &[u8]) -> Result<Digest> {
        if bytes.is_empty() || bytes.len() > collector_app::MAX_DAT_UPLOAD_BYTES {
            return Err(Error::Invalid(
                "Upload an extracted DAT file between 1 byte and 64 MiB.".into(),
            ));
        }
        let digest = Digest::new(HashAlgorithm::Sha256, hex::encode(Sha256::digest(bytes)))?;
        let directory = self.state.join("catalog-uploads");
        fs::create_dir_all(&directory).map_err(storage)?;
        let target = directory.join(&digest.hex);
        let mut staged = tempfile::NamedTempFile::new_in(&directory).map_err(storage)?;
        staged.write_all(bytes).map_err(storage)?;
        staged.as_file().sync_all().map_err(storage)?;
        match staged.persist_noclobber(&target) {
            Ok(_) => {}
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                let file = File::open(&target).map_err(storage)?;
                let valid = if file.metadata().map_err(storage)?.len() == bytes.len() as u64 {
                    let mut existing = Vec::with_capacity(bytes.len());
                    file.take(bytes.len() as u64 + 1)
                        .read_to_end(&mut existing)
                        .map_err(storage)?;
                    existing == bytes
                } else {
                    false
                };
                if !valid {
                    // Repair only private staging from freshly supplied bytes with
                    // this exact digest. Immutable archive snapshots are untouched.
                    error
                        .file
                        .persist(&target)
                        .map_err(|error| storage(error.error))?;
                }
            }
            Err(error) => return Err(storage(error.error)),
        }
        File::open(&directory)
            .and_then(|file| file.sync_all())
            .map_err(storage)?;
        Ok(digest)
    }
}
impl collector_app::UploadedCatalogPort for Store {
    fn stage_uploaded_catalog(&self, bytes: &[u8]) -> Result<Digest> {
        Store::stage_uploaded_catalog(self, bytes)
    }
    fn uploaded_catalog(
        &self,
        upload: &collector_app::UploadedDatCatalog,
    ) -> Result<Box<dyn collector_app::MediaReader>> {
        upload.validate()?;
        let file = File::open(self.state.join("catalog-uploads").join(&upload.digest.hex))
            .map_err(storage)?;
        if file.metadata().map_err(storage)?.len() != upload.bytes.0 {
            return Err(Error::Invalid(
                "Saved DAT upload length changed; upload the original DAT again.".into(),
            ));
        }
        Ok(Box::new(file))
    }
}

impl Store {
    pub(crate) fn convert_active_game_catalogs(&self) -> Result<()> {
        let mut db = lock(&self.db)?;
        let rows = {
            let mut statement=db.prepare("SELECT s.record,a.activated_at FROM private.active_catalog_snapshots a JOIN snapshots s ON s.id=a.snapshot_id AND s.collection_id=a.collection_id WHERE a.provider='org.junk.providers.local-dat'").map_err(storage)?;
            statement
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
                .map_err(storage)?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(storage)?
        };
        let tx = db.transaction().map_err(storage)?;
        for (raw, activated) in rows {
            let record: SnapshotRecord = serde_json::from_str(&raw).map_err(storage)?;
            if let Some(slot) = collector_app::game_catalog_slot(&record)? {
                tx.execute(
                    "INSERT OR IGNORE INTO private.active_game_catalogs VALUES(?,?,?,?,?,?)",
                    params![
                        record.collection_id.to_string(),
                        slot.system,
                        slot.catalog,
                        slot.byte_domain,
                        record.id.to_string(),
                        activated
                    ],
                )
                .map_err(storage)?;
            }
        }
        tx.commit().map_err(storage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::DateTime;

    #[test]
    fn same_second_observations_order_by_subsecond_timestamp() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path().join("archive"), root.path().join("state")).unwrap();
        let collection_id = CollectionId::new();
        let representation = Representation {
            id: RepresentationId::new(),
            role: RepresentationRole::PreservationMaster,
            format: "game-disc".into(),
            files: vec![StoredFile {
                visibility: Visibility::Shared,
                name: "disc.bin".into(),
                bytes: ByteLength(16),
                digest: Digest::sha256(b"game-disc-bytes!"),
            }],
            source: None,
            profile: None,
            requested_by: None,
        };
        let fingerprint = representation_fingerprint(&representation).unwrap();
        let operation = OperationId::new("org.junk.games.identify").unwrap();
        let make_record = |id: ObservationId, nanos: u32, matched: bool| PortableProcessingRecord {
            inputs: None,
            import_rebinding: None,
            observation: ProcessingObservation {
                id,
                collection_id,
                operation: operation.clone(),
                operation_version: 1,
                source_fingerprint: fingerprint.clone(),
                snapshot_id: None,
                support: OperationSupport::Supported,
                raw_observations: vec![],
                typed_result: ModuleData {
                    module: ModuleId("org.junk.games".into()),
                    schema_version: 1,
                    payload: RawJson::from_value(serde_json::json!({"matched": matched})),
                },
                limitations: vec![],
                created_at: DateTime::from_timestamp(1_700_000_000, nanos).unwrap(),
            },
        };
        // Give the older observation a larger id and write it second (higher
        // rowid) so only sub-second timestamp ordering puts `newer` first.
        let newer = make_record(ObservationId(uuid::Uuid::from_u128(1)), 900_000_000, true);
        let older = make_record(
            ObservationId(uuid::Uuid::from_u128(u128::MAX)),
            100_000_000,
            false,
        );
        {
            let mut db = lock(&store.db).unwrap();
            let tx = db.transaction().unwrap();
            project_processing(&tx, &newer).unwrap();
            project_processing(&tx, &older).unwrap();
            tx.commit().unwrap();
            let latest =
                latest_representation_observation(&db, &representation, operation.as_str())
                    .unwrap()
                    .expect("latest observation");
            assert_eq!(latest.observation.id, newer.observation.id);
        }

        let mut query = ProcessingQuery {
            collection_id,
            source: PackageScope::Representation(representation.id),
            source_fingerprint: fingerprint.clone(),
            operation: Some(operation.clone()),
            after: None,
            limit: 1,
        };
        let page1 = store.observations(&query).unwrap();
        assert_eq!(page1.items.len(), 1);
        assert_eq!(page1.items[0].id, newer.observation.id);
        let cursor = page1.next_cursor.expect("cursor to second observation");
        query.after = Some(cursor.parse().unwrap());
        let page2 = store.observations(&query).unwrap();
        assert_eq!(page2.items.len(), 1);
        assert_eq!(page2.items[0].id, older.observation.id);
        assert_eq!(page2.next_cursor, None);

        query.after = None;
        let group_page1 = store.grouped_observations(&query).unwrap();
        assert_eq!(group_page1.items.len(), 1);
        assert_eq!(group_page1.items[0].observation.id, newer.observation.id);
        let group_cursor = group_page1.next_cursor.expect("cursor to second group");
        query.after = Some(group_cursor.parse().unwrap());
        let group_page2 = store.grouped_observations(&query).unwrap();
        assert_eq!(group_page2.items.len(), 1);
        assert_eq!(group_page2.items[0].observation.id, older.observation.id);
        assert_eq!(group_page2.next_cursor, None);
    }
}
