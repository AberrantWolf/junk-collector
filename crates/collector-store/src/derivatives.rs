//! Infrastructure-owned scratch and historical derivative validation/cleanup.
use super::*;
use collector_app::{ConversionScratch, ConversionValidation};
use std::io::{Read, Seek, SeekFrom};

struct FileScratch(File);
impl Read for FileScratch {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(b)
    }
}
impl Write for FileScratch {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}
impl Seek for FileScratch {
    fn seek(&mut self, p: SeekFrom) -> std::io::Result<u64> {
        self.0.seek(p)
    }
}
impl ConversionScratch for FileScratch {
    fn discard_partial(&mut self) -> std::io::Result<()> {
        self.0.set_len(0)?;
        self.0.rewind()
    }
}

pub(crate) fn scratch(store: &Store) -> Result<Box<dyn ConversionScratch>> {
    Ok(Box::new(FileScratch(
        tempfile::tempfile_in(&store.state).map_err(storage)?,
    )))
}

impl Store {
    /// Startup checks derivative record relationships without reading every payload.
    /// Explicit reindex and recovery also check retained bytes. Neither is a new
    /// codec decode or a new claim of catalog verification.
    pub(crate) fn validate_derivative_projection(
        &self,
        db: &Connection,
        verify_payload: bool,
    ) -> Result<()> {
        let mut statement = db.prepare("SELECT record FROM captures").map_err(storage)?;
        let rows = statement
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(storage)?;
        for row in rows {
            let capture: Capture = serde_json::from_str(&row.map_err(storage)?).map_err(storage)?;
            for representation in &capture.representations {
                let recipe: Option<String> = db
                    .query_row(
                        "SELECT record FROM conversion_recipes WHERE id=? AND collection_id=?",
                        params![
                            representation.id.to_string(),
                            capture.collection_id.to_string()
                        ],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(storage)?;
                let Some(recipe) = recipe else {
                    let retained_validation: bool = db
                        .query_row(
                            "SELECT EXISTS(SELECT 1 FROM evidence WHERE id=? AND collection_id=?)",
                            params![
                                representation.id.to_string(),
                                capture.collection_id.to_string()
                            ],
                            |row| row.get(0),
                        )
                        .map_err(storage)?;
                    if retained_validation {
                        return Err(Error::Storage(
                            "derivative validation has no retained recipe".into(),
                        ));
                    }
                    continue;
                };
                let recipe: ConversionRecipe = serde_json::from_str(&recipe).map_err(storage)?;
                let evidence: archive_v3::EvidenceRecordV3 =
                    projected_record(db, "evidence", &representation.id.to_string())?;
                let validation =
                    validate_retained_derivative(&capture, representation, &recipe, &evidence)?;
                if !verify_payload {
                    continue;
                }
                let file = &representation.files[0];
                crate::files::safe_name(&file.name)?;
                let path = collection_path(db, &self.archive, capture.collection_id)?
                    .join("captures")
                    .join(capture.id.to_string())
                    .join("payload")
                    .join(representation.id.to_string())
                    .join(collector_core::archive_relative_path(&file.name));
                let (length, digest) = crate::files::hash_file(&path)?;
                if length != validation.bytes || digest != validation.digest {
                    return Err(Error::Storage(
                        "archived derivative payload does not match validation evidence".into(),
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Verify every path component from `base` through `target` is a normal path
/// segment and not a symlink, preventing traversal outside the archive root.
pub(crate) fn ensure_no_symlink_components(base: &Path, target: &Path) -> Result<()> {
    let rel = target
        .strip_prefix(base)
        .map_err(|_| Error::Storage("payload path escapes archive root".into()))?;
    let mut cur = base.to_path_buf();
    for component in rel.components() {
        match component {
            std::path::Component::Normal(part) => {
                cur.push(part);
                let meta = fs::symlink_metadata(&cur).map_err(storage)?;
                if meta.file_type().is_symlink() {
                    return Err(Error::Storage(format!(
                        "symlink in archive payload path {}",
                        cur.display()
                    )));
                }
            }
            std::path::Component::CurDir => {}
            _ => {
                return Err(Error::Storage(
                    "invalid path component in archive payload path".into(),
                ));
            }
        }
    }
    Ok(())
}

impl Store {
    /// Delete the payload folders of saved formats that a capture no longer
    /// lists. A folder is deleted only when its name is a representation with a
    /// conversion recipe in this collection whose source is one of this
    /// capture's originals, so originals and unknown folders are never touched.
    /// Running it again after a crash finishes what is left. Returns the bytes
    /// freed.
    pub(crate) fn discard_unlisted_derivative_payloads(
        &self,
        capture_id: CaptureId,
    ) -> Result<u64> {
        let _writer = lock(&self.writer)?;
        self.archive_guard.check()?;
        let capture = self.capture(capture_id)?;
        let (root, recipes) = {
            let db = lock(&self.db)?;
            let root = collection_path(&db, &self.archive, capture.collection_id)?
                .join("captures")
                .join(capture.id.to_string())
                .join("payload");
            if !root.try_exists().map_err(storage)? {
                return Ok(0);
            }
            ensure_no_symlink_components(&self.archive, &root)?;
            let mut recipes = Vec::new();
            for entry in fs::read_dir(&root).map_err(storage)? {
                let entry = entry.map_err(storage)?;
                if !entry.file_type().map_err(storage)?.is_dir() {
                    continue;
                }
                let Some(id) = entry
                    .file_name()
                    .to_str()
                    .and_then(|name| name.parse::<RepresentationId>().ok())
                else {
                    continue;
                };
                if capture.representations.iter().any(|r| r.id == id) {
                    continue;
                }
                let recipe: Option<String> = db
                    .query_row(
                        "SELECT record FROM conversion_recipes WHERE id=? AND collection_id=?",
                        params![id.to_string(), capture.collection_id.to_string()],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(storage)?;
                if let Some(recipe) = recipe {
                    recipes.push((
                        id,
                        serde_json::from_str::<ConversionRecipe>(&recipe).map_err(storage)?,
                    ));
                }
            }
            (root, recipes)
        };
        let mut freed = 0;
        for (id, recipe) in recipes {
            let from_this_capture = matches!(recipe.source_fingerprint.source,
            PackageScope::Representation(source) if capture.representations.iter().any(|r| {
                r.id == source && r.role == RepresentationRole::PreservationMaster
            }));
            if recipe.id.0 != id.0 || !from_this_capture {
                continue;
            }
            let folder = root.join(id.to_string());
            ensure_no_symlink_components(&self.archive, &folder)?;
            freed += directory_bytes(&folder)?;
            fs::remove_dir_all(&folder).map_err(storage)?;
        }
        if freed > 0 {
            sync_directory(&root)?;
        }
        Ok(freed)
    }
}

/// Sizes from directory metadata only; contents are never read.
pub(crate) fn directory_bytes(path: &Path) -> Result<u64> {
    let mut total = 0;
    for entry in fs::read_dir(path).map_err(storage)? {
        let entry = entry.map_err(storage)?;
        let kind = entry.file_type().map_err(storage)?;
        if kind.is_symlink() {
            return Err(Error::Storage("symlink in a saved format folder".into()));
        }
        total += if kind.is_dir() {
            directory_bytes(&entry.path())?
        } else {
            entry.metadata().map_err(storage)?.len()
        };
    }
    Ok(total)
}

impl Store {
    pub(crate) fn cleanup_derivative_scratch(&self) -> Result<()> {
        let root = self.state.join("derivative-scratch");
        if !root.try_exists().map_err(storage)? {
            return Ok(());
        }
        for entry in fs::read_dir(&root).map_err(storage)? {
            let entry = entry.map_err(storage)?;
            let name = entry.file_name();
            let parts = name
                .to_str()
                .unwrap_or_default()
                .split('.')
                .collect::<Vec<_>>();
            if entry.file_type().map_err(storage)?.is_dir()
                && parts.len() == 3
                && parts[0].parse::<JobId>().is_ok()
                && parts[1].parse::<TransactionId>().is_ok()
                && !parts[2].is_empty()
            {
                // Both process locks are held and journal recovery has already
                // settled publication. These are disposable copies, never masters.
                fs::remove_dir_all(entry.path()).map_err(storage)?;
            }
        }
        sync_directory(&root)
    }
}

fn validate_retained_derivative(
    capture: &Capture,
    representation: &Representation,
    recipe: &ConversionRecipe,
    evidence: &archive_v3::EvidenceRecordV3,
) -> Result<ConversionValidation> {
    let validation: ConversionValidation =
        serde_json::from_value(evidence.details["validation"].clone()).map_err(storage)?;
    validation.validate_recipe(recipe)?;
    let source = match recipe.source_fingerprint.source {
        PackageScope::Representation(id) => id,
        _ => return Err(Error::Conflict),
    };
    let source_rep = capture
        .representations
        .iter()
        .find(|r| r.id == source)
        .ok_or(Error::Conflict)?;
    let (format, role, profile) = match recipe.settings {
        ConversionSettings::Flac { .. } => (
            "flac",
            RepresentationRole::LosslessDerivative,
            ConversionProfile::Flac,
        ),
        ConversionSettings::Opus { bitrate_kbps, .. } => (
            "opus",
            RepresentationRole::LossyDerivative,
            ConversionProfile::Opus { bitrate_kbps },
        ),
    };
    if recipe.tracks.len() != 1
        || recipe.id.0 != representation.id.0
        || representation.source != Some(source)
        || representation.format != format
        || representation.role != role
        || representation.profile.as_ref() != Some(&profile)
        || !matches!(source_rep.role, RepresentationRole::PreservationMaster)
        || evidence.id.0 != representation.id.0
        || evidence.collection_id != capture.collection_id
        || evidence.representation_ids != vec![representation.id]
        || !matches!(evidence.kind, EvidenceKind::DerivativeValidation)
        || evidence.outcome != EvidenceOutcome::Passed
        || evidence.details["recipe_id"] != serde_json::json!(recipe.id)
        || evidence.inputs
            != vec![
                recipe.source_fingerprint.digest.clone(),
                recipe.digest.clone(),
            ]
        || evidence.implementation != recipe.encoder
        || evidence.implementation_version != recipe.encoder_version
        || representation.files.len() != 1
        || representation.files[0].bytes != validation.bytes
        || representation.files[0].digest != validation.digest
    {
        return Err(Error::Storage(
            "inconsistent archived derivative evidence".into(),
        ));
    }
    Ok(validation)
}
