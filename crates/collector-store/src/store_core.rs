use crate::*;

impl Store {
    /// Startup configuration shared by all Store/command clones. Pending Jobs
    /// and their durable claims are preserved when limits change after restart.
    pub fn with_job_settings(self, settings: collector_app::JobSettings) -> Result<Self> {
        settings.validate()?;
        lock(&self.job_dispatch)?.settings = settings;
        Ok(self)
    }

    /// Open an enrolled installation without creating directories or identities.
    pub fn open_existing(
        archive: impl AsRef<Path>,
        state: impl AsRef<Path>,
        mount: Option<ArchiveMount>,
    ) -> Result<Self> {
        if !state
            .as_ref()
            .join("private.sqlite")
            .try_exists()
            .map_err(storage)?
        {
            return Err(Error::Unavailable("private state missing; restore the complete paired recovery point or use setup for an explicit fresh installation".into()));
        }
        Self::open_guarded(
            archive.as_ref(),
            state.as_ref(),
            Arc::new(NoPublicationFault),
            Arc::new(SystemClock::default()),
            mount,
        )
    }

    /// Explicit fresh setup (or idempotent reopen of an already bound installation).
    pub fn initialize(
        archive: impl AsRef<Path>,
        state: impl AsRef<Path>,
        mount: Option<ArchiveMount>,
    ) -> Result<Self> {
        let private_exists = state
            .as_ref()
            .join("private.sqlite")
            .try_exists()
            .map_err(storage)?;
        if !private_exists
            && state
                .as_ref()
                .join("archive-binding")
                .try_exists()
                .map_err(storage)?
            && !storage_guard::initialization_pending(state.as_ref())?
        {
            return Err(Error::Unavailable("private database missing from an enrolled installation; restore complete private state before setup".into()));
        }
        let archive_only = !private_exists
            && archive
                .as_ref()
                .join("collections")
                .try_exists()
                .map_err(storage)?;
        storage_guard::enroll(
            archive.as_ref(),
            state.as_ref(),
            mount.as_ref(),
            archive_only,
        )?;
        Self::open_guarded(
            archive.as_ref(),
            state.as_ref(),
            Arc::new(NoPublicationFault),
            Arc::new(SystemClock::default()),
            mount,
        )
    }

    /// Explicit stopped-server adoption of an existing archive, never automatic.
    pub fn enroll_archive(
        archive: impl AsRef<Path>,
        state: impl AsRef<Path>,
        mount: Option<ArchiveMount>,
    ) -> Result<()> {
        storage_guard::enroll(archive.as_ref(), state.as_ref(), mount.as_ref(), true)
    }

    /// Initialization-capable embedded opener. Executable startup uses open_existing.
    pub fn open(archive: impl AsRef<Path>, state: impl AsRef<Path>) -> Result<Self> {
        Self::open_with_dependencies(
            archive,
            state,
            Arc::new(NoPublicationFault),
            Arc::new(SystemClock::default()),
        )
    }

    #[doc(hidden)]
    pub fn open_with_publication_fault(
        archive: impl AsRef<Path>,
        state: impl AsRef<Path>,
        publication_fault: std::sync::Arc<dyn PublicationFaultInjector>,
    ) -> Result<Self> {
        Self::open_with_dependencies(
            archive,
            state,
            publication_fault,
            Arc::new(SystemClock::default()),
        )
    }

    #[doc(hidden)]
    pub fn open_with_clock(
        archive: impl AsRef<Path>,
        state: impl AsRef<Path>,
        clock: Arc<dyn Clock>,
    ) -> Result<Self> {
        Self::open_with_dependencies(archive, state, Arc::new(NoPublicationFault), clock)
    }

    pub(crate) fn open_with_dependencies(
        archive: impl AsRef<Path>,
        state: impl AsRef<Path>,
        publication_fault: Arc<dyn PublicationFaultInjector>,
        clock: Arc<dyn Clock>,
    ) -> Result<Self> {
        if state
            .as_ref()
            .join("archive-binding")
            .try_exists()
            .map_err(storage)?
            && !state
                .as_ref()
                .join("private.sqlite")
                .try_exists()
                .map_err(storage)?
            && !storage_guard::initialization_pending(state.as_ref())?
        {
            return Err(Error::Unavailable("private database missing from an enrolled installation; restore complete private state".into()));
        }
        let archive_only = !state
            .as_ref()
            .join("private.sqlite")
            .try_exists()
            .map_err(storage)?
            && archive
                .as_ref()
                .join("collections")
                .try_exists()
                .map_err(storage)?;
        storage_guard::enroll(archive.as_ref(), state.as_ref(), None, archive_only)?;
        Self::open_guarded(
            archive.as_ref(),
            state.as_ref(),
            publication_fault,
            clock,
            None,
        )
    }

    pub(crate) fn open_guarded(
        archive: &Path,
        state: &Path,
        publication_fault: Arc<dyn PublicationFaultInjector>,
        clock: Arc<dyn Clock>,
        mount: Option<ArchiveMount>,
    ) -> Result<Self> {
        let archive_guard = storage_guard::ArchiveGuard::open(archive, state, mount)?;
        let startup = std::time::Instant::now();
        tracing::info!("opening archive and private state");
        let archive = fs::canonicalize(archive).map_err(storage)?;
        let state = fs::canonicalize(state).map_err(storage)?;
        if state.starts_with(&archive) || archive.starts_with(&state) {
            return Err(Error::Invalid(
                "archive and private state must be separate directories".into(),
            ));
        }
        private_directory(&state)?;
        let private_lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(state.join(".private.lock"))
            .map_err(storage)?;
        private_lock
            .try_lock_exclusive()
            .map_err(|error| process_lock_error(error, "private state"))?;
        let private_lock = ProcessLock(private_lock);
        archive_guard.check()?;
        let archive = archive_guard.path();
        let archive_lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(archive.join(".writer.lock"))
            .map_err(storage)?;
        archive_lock
            .try_lock_exclusive()
            .map_err(|error| process_lock_error(error, "archive"))?;
        let archive_lock = ProcessLock(archive_lock);
        for root in [&archive, &state] {
            ensure_restore_complete(root)?;
        }
        for dir in ["collections", ".staging", ".transactions"] {
            fs::create_dir_all(archive.join(dir)).map_err(storage)?;
        }
        let journal_store = publication::PublicationJournalStore::new(&archive);
        journal_store.initialize()?;
        let mut recovery_report = journal_store.inspect_and_reconcile()?;
        for transaction_id in &recovery_report.pending {
            journal_store.abort(*transaction_id)?;
        }
        fs::create_dir_all(state.join("uploads")).map_err(storage)?;
        fs::create_dir_all(state.join("imports")).map_err(storage)?;
        let mut db = index_checkpoint::open_catalog(&state)?;
        db.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(storage)?;
        db.pragma_update(None, "foreign_keys", true)
            .map_err(storage)?;
        db.execute(
            "ATTACH DATABASE ? AS private",
            [state.join("private.sqlite").to_string_lossy().as_ref()],
        )
        .map_err(storage)?;
        for schema in ["main", "private"] {
            let mode: String = db
                .query_row(&format!("PRAGMA {schema}.journal_mode=WAL"), [], |row| {
                    row.get(0)
                })
                .map_err(storage)?;
            if !mode.eq_ignore_ascii_case("wal") {
                return Err(Error::Storage(format!(
                    "{schema} SQLite database could not enter WAL mode"
                )));
            }
        }
        // The catalog is a rebuildable projection of the archive, so NORMAL in
        // WAL mode avoids an fsync per summary/projection commit without
        // risking corruption; private state keeps FULL durability.
        db.pragma_update(Some("main"), "synchronous", "NORMAL")
            .map_err(storage)?;
        db.pragma_update(Some("private"), "synchronous", "FULL")
            .map_err(storage)?;
        db.pragma_update(None, "temp_store", "MEMORY")
            .map_err(storage)?;
        db.pragma_update(None, "cache_size", -16000i64)
            .map_err(storage)?;
        migrate_databases(&mut db)?;
        collection_management::install_indexes(&db)?;
        collection_management::finish_interrupted(&mut db, &archive)?;
        item_purge::settle_at_startup(&mut db, &archive, &state)?;
        asset_purge::settle_at_startup(&mut db, &archive)?;
        if !recovery_report.unknown_staging.is_empty() {
            let mut statement = db.prepare(
                "SELECT directory FROM private.import_publication_stages WHERE directory IS NOT NULL
                 UNION SELECT directory FROM private.retired_capture_stages"
            ).map_err(storage)?;
            let known = statement
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(storage)?
                .collect::<std::result::Result<std::collections::HashSet<_>, _>>()
                .map_err(storage)?;
            recovery_report
                .unknown_staging
                .retain(|name| !known.contains(name));
        }
        reconcile_collection_creations(&mut db, &archive)?;
        commands::recover(&mut db, &archive, &state)?;
        let (reusable, metadata_files) = index_checkpoint::reusable(&db, &archive)?;
        let reusable = reusable
            && recovery_report.pending.is_empty()
            && recovery_report.committed.is_empty()
            && recovery_report.completed.is_empty();
        if !reusable {
            // A deletion that couldn't be settled above is left out.
            let _hidden = item_purge::HideRuns::new(&db, &archive, &state)?;
            migration::migrate_schema_one(&archive)?;
            migration_v3::migrate_schema_two(&archive)?;
        }
        tracing::info!(
            elapsed_ms = startup.elapsed().as_millis(),
            "startup recovery and migrations complete"
        );
        let readers = Arc::new(read_pool::ReadPool::open(&state)?);
        archive_guard.check()?;
        archive_guard.start_probe()?;
        let mut store = Self {
            archive,
            readers,
            state,
            db: Arc::new(Mutex::guarded(db, &archive_guard).with_write_admission()),
            writer: Arc::new(Mutex::guarded((), &archive_guard).with_archive_io()),
            uploads: Arc::new(Mutex::guarded((), &archive_guard)),
            job_publication_gate: Arc::new(Mutex::guarded((), &archive_guard)),
            job_dispatch: Arc::new(Mutex::guarded(
                collector_app::JobDispatchPolicy::default(),
                &archive_guard,
            )),
            archive_guard: archive_guard.clone(),
            recovery_report,
            catalog_reused: false,
            receipt: None,
            command_result: None,
            publication_fault: Arc::new(storage_guard::GuardedPublicationFault {
                inner: publication_fault,
                guard: archive_guard.clone(),
            }),
            clock,
            _archive_lock: Arc::new(archive_lock),
            _private_lock: Arc::new(private_lock),
        };
        store.cleanup_derivative_scratch()?;
        store.catalog_reused = reusable;
        if !store.catalog_reused {
            store.reindex_catalog(false)?;
        }
        // From here on, nothing new may be admitted for a deleted collection.
        store.guard_collection_admission()?;
        store.finish_interrupted_kept_entries()?;
        tracing::info!(
            reused = store.catalog_reused,
            metadata_files,
            "startup catalog checkpoint resolved"
        );
        tracing::info!(
            elapsed_ms = startup.elapsed().as_millis(),
            "startup catalog ready"
        );
        {
            let db = lock(&store.db)?;
            library_care::refresh_picked_match_flags(&db)?;
            library_care::refresh_review_reasons(&db)?;
        }
        store.convert_active_game_catalogs()?;
        store.rebuild_scan_admissions()?;
        store.recover_private_publications()?;
        store.reconcile_job_publications()?;
        store.reconcile_import_cleanup()?;
        if let Err(error) = store.reconcile_published_import_staging() {
            tracing::warn!(%error, "published import staging cleanup pending");
        }
        tracing::info!(
            elapsed_ms = startup.elapsed().as_millis(),
            "startup private-state reconciliation complete"
        );
        let journal_store = publication::PublicationJournalStore::new(&store.archive);
        for transaction_id in &store.recovery_report.committed {
            journal_store.advance(
                *transaction_id,
                publication::PublicationPhase::ProjectionApplied,
            )?;
            journal_store.finish(*transaction_id)?;
        }
        tracing::info!(
            elapsed_ms = startup.elapsed().as_millis(),
            "startup store ready"
        );
        store.archive_guard.check()?;
        storage_guard::finish_initialization(&store.state)?;
        Ok(store)
    }
    pub(crate) fn read_db(&self) -> Result<read_pool::ReadLease<'_>> {
        self.archive_guard.check_local_operation()?;
        let db = self.readers.acquire()?;
        self.archive_guard.check_freshness()?;
        Ok(db)
    }

    /// Whether startup reused the already maintained projection after metadata checks.
    pub fn catalog_reused_at_startup(&self) -> bool {
        self.catalog_reused
    }
    /// Startup's read-only classification of durable publication state.
    /// Unknown staging is retained for explicit operator inspection.
    pub fn recovery_report(&self) -> &RecoveryReport {
        &self.recovery_report
    }
    pub fn server_id(&self) -> Result<ServerId> {
        let db = lock(&self.db)?;
        let value: Option<String> = db
            .query_row(
                "SELECT value FROM private.settings WHERE key='server_id'",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(storage)?;
        if let Some(value) = value {
            return value.parse().map_err(storage);
        }
        let id = ServerId::new();
        db.execute(
            "INSERT INTO private.settings VALUES ('server_id',?)",
            [id.to_string()],
        )
        .map_err(storage)?;
        Ok(id)
    }
    /// Rebuild committed metadata and validate prepared derivative payloads.
    /// No grants are reconstructed. Startup uses the metadata-only variant.
    pub fn reindex(&self) -> Result<()> {
        self.reindex_catalog(true)?;
        self.convert_active_game_catalogs()
    }

    pub(crate) fn reindex_catalog(&self, verify_derivative_bytes: bool) -> Result<()> {
        let _writer = lock(&self.writer)?;
        let mut collections = Vec::new();
        let mut records = Vec::new();
        let mut lists = Vec::new();
        let mut works = Vec::new();
        let mut editions = Vec::new();
        let mut captures = Vec::new();
        let mut capture_locators = Vec::new();
        let mut assets_v3 = Vec::new();
        let mut evidence_v3 = Vec::new();
        let mut unlisted_evidence = Vec::new();
        let mut listed_evidence = std::collections::BTreeSet::new();
        // Saved deletions that couldn't be settled are left out whole.
        let hidden = item_purge::HideRuns::new(&*lock(&self.db)?, &self.archive, &self.state)?;
        let pending_evidence = &hidden.evidence;
        let purged = collection_management::purged_ids(&*lock(&self.db)?)?;
        for dir in directories(&self.archive.join("collections"))? {
            // A deleted collection's folder may still be waiting for removal.
            if collection_management::is_purged_folder(&dir, &purged) {
                continue;
            }
            let path = dir.join("collection.toml");
            if !path.try_exists().map_err(storage)? {
                continue;
            }
            let mut collection: Collection =
                toml::from_str(&fs::read_to_string(&path).map_err(storage)?).map_err(storage)?;
            let binding_revisions = read_latest_records::<CollectionBindingRevision>(
                &dir.join("collection_metadata"),
                collection.id,
            )?;
            if binding_revisions.len() > 1
                || (!binding_revisions.is_empty()
                    && !matches!(collection.binding, CollectionBinding::LegacyUnassigned))
            {
                return Err(Error::Storage(
                    "collection has ambiguous binding metadata".into(),
                ));
            }
            if let Some(binding) = binding_revisions.into_iter().next() {
                binding.validate()?;
                if binding.revision != Revision(collection.revision.0 + 1) {
                    return Err(Error::Storage(
                        "collection binding revision does not follow its creation manifest".into(),
                    ));
                }
                collection.revision = binding.revision;
                collection.binding = binding.binding;
            }
            collection_management::apply_latest_name(&dir, &mut collection)?;
            collections.push((collection.clone(), dir.clone()));
            for list in read_latest_records::<CollectionList>(&dir.join("lists"), collection.id)? {
                list.validate()?;
                lists.push(list);
            }
            assets_v3.extend(
                migration_v3::read_assets(&dir, collection.id)?
                    .into_iter()
                    .filter(|asset| !hidden.assets.contains(&asset.asset.id.to_string())),
            );
            // Evidence a saved deletion plan is removing counts as gone, even
            // where the surviving entry's last revision still lists it.
            evidence_v3.extend(
                migration_v3::read_evidence(&dir, collection.id)?
                    .into_iter()
                    .filter(|evidence| !pending_evidence.contains(&evidence.id.to_string())),
            );
            works.extend(read_latest_records::<Work>(
                &dir.join("works"),
                collection.id,
            )?);
            editions.extend(read_latest_records::<Edition>(
                &dir.join("editions"),
                collection.id,
            )?);

            let items_dir = dir.join("items");
            if !items_dir.try_exists().map_err(storage)? {
                continue;
            }
            for item_dir in directories(&items_dir)? {
                let versions_dir = item_dir.join("revisions");
                if !versions_dir.try_exists().map_err(storage)? {
                    continue;
                }
                let mut versions = directories(&versions_dir)?;
                versions.sort();
                if let Some(version) = versions.last() {
                    if version
                        .join("manifest.v3.toml")
                        .try_exists()
                        .map_err(storage)?
                    {
                        let (item, references) = migration_v3::read_item(version, collection.id)?;
                        let referenced = references
                            .iter()
                            .map(|reference| (reference.id, reference.sha256.as_str()))
                            .collect::<std::collections::BTreeMap<_, _>>();
                        for reference in references.iter().filter(|reference| {
                            !pending_evidence.contains(&reference.id.to_string())
                        }) {
                            let evidence = evidence_v3
                                .iter()
                                .find(|evidence| {
                                    evidence.id == reference.id
                                        && evidence.collection_id == collection.id
                                })
                                .ok_or_else(|| {
                                    Error::Storage(
                                        "schema-3 Item references missing Evidence".into(),
                                    )
                                })?;
                            let bytes = serde_json::to_vec_pretty(evidence).map_err(storage)?;
                            if reference.sha256 != Digest::sha256(&bytes).hex {
                                return Err(Error::Storage(
                                    "schema-3 Item Evidence reference digest mismatch".into(),
                                ));
                            }
                        }
                        listed_evidence.extend(referenced.keys().copied());
                        // Decided below, once every Capture has been read.
                        unlisted_evidence.extend(
                            evidence_v3
                                .iter()
                                .filter(|evidence| {
                                    evidence.item_id == Some(item.id)
                                        && !referenced.contains_key(&evidence.id)
                                })
                                .map(|evidence| (item.id, evidence.id)),
                        );
                        records.push((
                            RevisionRecord {
                                item: item.into_item(vec![], vec![]),
                                evidence: vec![],
                                legacy: None,
                            },
                            item_dir,
                        ));
                        continue;
                    }
                    let migrated_manifest = version.join("manifest.v2.toml");
                    let (manifest_path, record_path) =
                        if migrated_manifest.try_exists().map_err(storage)? {
                            (migrated_manifest, version.join("record.v2.json"))
                        } else {
                            (version.join("manifest.toml"), version.join("record.json"))
                        };
                    let manifest: Manifest =
                        toml::from_str(&fs::read_to_string(manifest_path).map_err(storage)?)
                            .map_err(storage)?;
                    if manifest.schema_version != 2 {
                        return Err(Error::Unavailable(
                            "unsupported archive revision schema".into(),
                        ));
                    }
                    let bytes = fs::read(record_path).map_err(storage)?;
                    if Digest::sha256(&bytes).hex != manifest.record_sha256 {
                        return Err(Error::Storage("archive metadata digest mismatch; restore or explicitly repair before writing".into()));
                    }
                    let record: RevisionRecord = serde_json::from_slice(&bytes).map_err(storage)?;
                    record.item.validate()?;
                    if record.item.id != manifest.item_id
                        || record.item.revision != manifest.revision
                        || record.item.collection_id != collection.id
                        || manifest.collection_id != collection.id
                    {
                        return Err(Error::Storage("archive identity mismatch".into()));
                    }
                    migration::emit_capture_records(&dir, &record.item)?;
                    records.push((record, item_dir));
                }
            }
        }
        // Compatibility snapshots may finish an interrupted item/capture publication,
        // but only standalone records decide the current capture state.
        for (collection, dir) in &collections {
            for record in migration_v3::read_captures(dir, collection.id)? {
                if let Some(locator) = record.legacy_root {
                    capture_locators.push((record.capture.id, locator));
                }
                captures.push(record.capture);
            }
        }
        // Evidence is published before the entry revision that lists it, so
        // a stop between the two leaves a whole record the entry doesn't
        // list yet. It is kept when every file set it names belongs to one
        // of the entry's own Captures (an import's files are saved before
        // its Evidence); the entry's next revision (the resumed or retried
        // publication, or any later save) then lists it, since every
        // revision lists all of the entry's catalog Evidence. Anything else
        // would make the entry claim checks on files it doesn't have, so it
        // is left out of the catalog, but stays in the archive. Neither case
        // stops the server from starting.
        for (item_id, evidence_id) in unlisted_evidence {
            if listed_evidence.contains(&evidence_id) {
                // Another entry's revision lists it; that check passed above.
                continue;
            }
            let Some(index) = evidence_v3
                .iter()
                .position(|evidence| evidence.id == evidence_id)
            else {
                continue;
            };
            let evidence = &evidence_v3[index];
            let own = captures
                .iter()
                .filter(|capture| {
                    capture.collection_id == evidence.collection_id
                        && capture.association.item_id == Some(item_id)
                })
                .flat_map(|capture| capture.representations.iter().map(|value| value.id))
                .collect::<std::collections::BTreeSet<_>>();
            if !evidence.representation_ids.is_empty()
                && evidence
                    .representation_ids
                    .iter()
                    .all(|id| own.contains(id))
            {
                tracing::warn!(
                    item = %item_id,
                    evidence = %evidence_id,
                    "entry's latest revision does not list this Evidence yet; kept for its next revision"
                );
            } else {
                tracing::warn!(
                    item = %item_id,
                    evidence = %evidence_id,
                    "Evidence names files outside its entry and the entry doesn't list it; left out of the catalog, kept in the archive"
                );
                evidence_v3.remove(index);
            }
        }
        for (record, _) in &mut records {
            record.item.captures = captures
                .iter()
                .filter(|capture| {
                    capture.collection_id == record.item.collection_id
                        && capture.association.item_id == Some(record.item.id)
                })
                .cloned()
                .collect();
            let inherited_work = item_work_id(&record.item, &editions);
            let mut item_assets = std::collections::BTreeMap::new();
            for asset in assets_v3
                .iter()
                .filter(|asset| {
                    !asset.deleted
                        && asset_belongs_to_item(&asset.asset, &record.item, inherited_work)
                })
                .map(|asset| asset.asset.clone())
                .chain(record.item.assets.clone())
            {
                item_assets.insert(asset.id, asset);
            }
            record.item.assets = item_assets.into_values().collect();
        }
        let mut graphs = Vec::<CollectionGraph>::new();
        for (collection, _) in &collections {
            let items = records
                .iter()
                .filter(|(record, _)| record.item.collection_id == collection.id)
                .map(|(record, _)| record.item.clone())
                .collect::<Vec<_>>();
            let graph = CollectionGraph {
                works: works
                    .iter()
                    .filter(|work| work.collection_id == collection.id)
                    .cloned()
                    .collect(),
                editions: editions
                    .iter()
                    .filter(|edition| edition.collection_id == collection.id)
                    .cloned()
                    .collect(),
                captures: captures
                    .iter()
                    .filter(|capture| capture.collection_id == collection.id)
                    .cloned()
                    .collect(),
                assets: {
                    let mut values = std::collections::BTreeMap::new();
                    for asset in assets_v3
                        .iter()
                        .filter(|asset| asset.collection_id == collection.id && !asset.deleted)
                        .map(|asset| asset.asset.clone())
                        .chain(items.iter().flat_map(|item| item.assets.clone()))
                    {
                        values.insert(asset.id, asset);
                    }
                    values.into_values().collect()
                },
                items,
            };
            graph.validate_for_collection(collection)?;
            for previous in &graphs {
                graph.validate_disjoint(previous)?;
            }
            graphs.push(graph);
        }
        let item_owners = records
            .iter()
            .map(|(record, _)| (record.item.id, record.item.collection_id))
            .collect::<std::collections::BTreeMap<_, _>>();
        let capture_owners = captures
            .iter()
            .map(|capture| (capture.id, capture.collection_id))
            .collect::<std::collections::BTreeMap<_, _>>();
        let source_owners = captures
            .iter()
            .flat_map(|capture| {
                capture
                    .representations
                    .iter()
                    .map(move |source| (source.id, capture.collection_id))
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        for list in &lists {
            for entry in &list.entries {
                let item_id = match entry.target {
                    ListTarget::Item { item_id } | ListTarget::MusicTrack { item_id, .. } => {
                        item_id
                    }
                };
                if item_owners
                    .get(&item_id)
                    .is_some_and(|owner| *owner != list.collection_id)
                {
                    return Err(Error::Invalid(
                        "list target belongs to another collection".into(),
                    ));
                }
                if let ListTarget::MusicTrack {
                    capture_id,
                    source_representation_id,
                    ..
                } = entry.target
                    && (capture_owners
                        .get(&capture_id)
                        .is_some_and(|owner| *owner != list.collection_id)
                        || source_owners
                            .get(&source_representation_id)
                            .is_some_and(|owner| *owner != list.collection_id))
                {
                    return Err(Error::Invalid(
                        "playlist source belongs to another collection".into(),
                    ));
                }
            }
        }
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        tx.execute_batch(
            "DELETE FROM library_entry_attempts; DELETE FROM library_entry_basics; DELETE FROM library_entries; DELETE FROM library_entry_versions; DELETE FROM collection_lists; DELETE FROM metadata_language_display; DELETE FROM metadata_health; DELETE FROM album_group_members; DELETE FROM metadata_authorities; DELETE FROM metadata_candidates; DELETE FROM browse_items; DELETE FROM music_credits; DELETE FROM music_search; DELETE FROM collections; DELETE FROM items; DELETE FROM search; DELETE FROM evidence; DELETE FROM assets; DELETE FROM works; DELETE FROM editions; DELETE FROM captures; DELETE FROM components; DELETE FROM legacy_payload_locators;",
        )
        .map_err(storage)?;
        for (collection, path) in collections {
            tx.execute(
                "INSERT INTO collections VALUES (?,?,?)",
                params![
                    collection.id.to_string(),
                    serde_json::to_string(&collection).map_err(storage)?,
                    relative(&self.archive, &path)?
                ],
            )
            .map_err(storage)?;
        }
        for list in lists {
            collection_lists::project(&tx, &list)?;
        }
        for work in works {
            tx.execute(
                "INSERT INTO works VALUES (?,?,?,?)",
                params![
                    work.id.to_string(),
                    work.collection_id.to_string(),
                    work.revision.0,
                    serde_json::to_string(&work).map_err(storage)?
                ],
            )
            .map_err(storage)?;
        }
        for edition in editions {
            tx.execute(
                "INSERT INTO editions VALUES (?,?,?,?,?)",
                params![
                    edition.id.to_string(),
                    edition.collection_id.to_string(),
                    edition.revision.0,
                    edition.work_id.map(|id| id.to_string()),
                    serde_json::to_string(&edition).map_err(storage)?
                ],
            )
            .map_err(storage)?;
        }
        for capture in captures {
            project_capture(&tx, &capture)?;
        }
        for (capture_id, locator) in capture_locators {
            tx.execute(
                "INSERT INTO legacy_payload_locators(capture_id,item_id,relative_path) VALUES(?,?,?)",
                params![capture_id.to_string(), locator.item_id.to_string(), locator.relative_path],
            )
            .map_err(storage)?;
        }
        for asset in assets_v3 {
            tx.execute(
                "INSERT INTO assets(id,collection_id,revision,record,deleted) VALUES(?,?,?,?,?)",
                params![
                    asset.asset.id.to_string(),
                    asset.collection_id.to_string(),
                    asset.revision.0,
                    serde_json::to_string(&asset).map_err(storage)?,
                    asset.deleted
                ],
            )
            .map_err(storage)?;
        }
        for evidence in evidence_v3 {
            tx.execute(
                "INSERT INTO evidence(id,collection_id,item_id,record) VALUES(?,?,?,?)",
                params![
                    evidence.id.to_string(),
                    evidence.collection_id.to_string(),
                    evidence.item_id.map(|id| id.to_string()),
                    serde_json::to_string(&evidence).map_err(storage)?
                ],
            )
            .map_err(storage)?;
        }
        for (record, path) in records {
            project(&tx, &record, &relative(&self.archive, &path)?)?;
            let added = browse::first_record_time(&path, record.item.collection_id)?;
            browse::set_added(&tx, record.item.id, added)?;
        }
        self.project_v4_records(&tx)?;
        self.validate_derivative_projection(&tx, verify_derivative_bytes)?;
        let ids = tx
            .prepare("SELECT id FROM items")
            .map_err(storage)?
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(storage)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(storage)?;
        for id in ids {
            music_search::refresh(&tx, id.parse().map_err(storage)?)?;
        }
        self.record_command(&tx, &())?;
        index_checkpoint::rebuilt(&tx, &self.archive)?;
        if hidden.undoable {
            // Once that deletion is undone its folders are back, and the
            // next start must rebuild to show them.
            tx.execute("DELETE FROM catalog_checkpoint", [])
                .map_err(storage)?;
        }
        self.archive_guard.check()?;
        tx.commit().map_err(storage)?;
        Ok(())
    }
    pub(crate) fn item_path(&self, id: ItemId) -> Result<PathBuf> {
        let path: String = self
            .read_db()?
            .query_row("SELECT path FROM items WHERE id=?", [id.to_string()], |r| {
                r.get(0)
            })
            .optional()
            .map_err(storage)?
            .ok_or(Error::NotFound)?;
        Ok(self.archive.join(path))
    }
    /// Brings the catalog row of an entry up to its newest revision in the
    /// archive. A publication in this process that failed after moving the
    /// entry's revision folder into place, but before writing the catalog
    /// row, leaves the catalog one revision behind; the next attempt would
    /// otherwise write that same revision number again with different bytes
    /// and be refused. (Startup rebuilds the catalog in that case anyway.)
    /// The entry's row moves forward, and so do the rows of any Capture
    /// revisions the same save wrote for it. Evidence rows are adopted by
    /// `committed_evidence_under_writer`, and artwork rows are caught up by
    /// `catch_up_asset_projection_under_writer` when they are next written.
    /// Every entry save runs this first. The caller holds the archive writer.
    pub(crate) fn catch_up_item_projection_under_writer(&self, id: ItemId) -> Result<()> {
        let projected: Option<(u64, String)> = lock(&self.db)?
            .query_row(
                "SELECT revision,path FROM items WHERE id=?",
                [id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(storage)?;
        let Some((projected, path)) = projected else {
            return Ok(());
        };
        let item_path = self.archive.join(&path);
        // New revisions go under the entry's bare id (see
        // `publish_v3_revision_controlled`), whatever folder the catalog
        // row names.
        let revisions_path = item_path
            .parent()
            .ok_or_else(|| Error::Storage("Item archive path has no parent".into()))?
            .join(id.to_string())
            .join("revisions");
        let Some(latest) = newer_revision(&revisions_path, projected)? else {
            return Ok(());
        };
        if !latest
            .join("manifest.v3.toml")
            .try_exists()
            .map_err(storage)?
        {
            return Ok(());
        }
        let current = self.item(id)?;
        let (newest, _) = migration_v3::read_item(&latest, current.collection_id)?;
        if newest.id != id || newest.revision <= current.revision {
            return Ok(());
        }
        let item = newest.into_item(vec![], current.assets);
        // The same failed save may also have written Capture revisions for
        // this entry: it does that, after the entry's revision, for a
        // Capture that had no catalog row yet (an entry from before Captures
        // had their own rows). Read them with the reader a full rebuild uses
        // and bring the rows forward too. This runs only after such a
        // failure, so reading the collection's Capture records costs nothing
        // in normal saves; no payload is read.
        let collection_dir = item_path
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| Error::Storage("item path has no collection parent".into()))?;
        let entry_captures = migration_v3::read_captures(collection_dir, current.collection_id)?
            .into_iter()
            .filter(|record| record.capture.association.item_id == Some(id))
            .collect::<Vec<_>>();
        let mut published = ["record.v3.json", "manifest.v3.toml"]
            .into_iter()
            .map(|file| relative(&self.archive, &latest.join(file)))
            .collect::<Result<Vec<_>>>()?;
        let behind = {
            let db = lock(&self.db)?;
            let mut behind = Vec::new();
            for record in entry_captures {
                let projected = projected_revision(
                    &db,
                    "captures",
                    &record.capture.id.to_string(),
                    record.capture.collection_id,
                )?;
                if record.capture.revision.0 > projected {
                    behind.push(record);
                }
            }
            behind
        };
        for record in &behind {
            let revision = collection_dir
                .join("captures")
                .join(record.capture.id.to_string())
                .join("revisions")
                .join(format!("{:020}", record.capture.revision.0));
            for file in ["record.v3.json", "manifest.v3.toml"] {
                let file = revision.join(file);
                if file.try_exists().map_err(storage)? {
                    published.push(relative(&self.archive, &file)?);
                }
            }
        }
        let checkpoint = index_checkpoint::PublishedCheckpoint::observe(&self.archive, &published)?;
        let path = relative(&self.archive, &item_path)?;
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        project(
            &tx,
            &RevisionRecord {
                item,
                evidence: vec![],
                legacy: None,
            },
            &path,
        )?;
        for record in &behind {
            project_capture(&tx, &record.capture)?;
            if let Some(locator) = &record.legacy_root {
                tx.execute(
                    "INSERT INTO legacy_payload_locators(capture_id,item_id,relative_path) VALUES(?,?,?) ON CONFLICT(capture_id) DO UPDATE SET item_id=excluded.item_id,relative_path=excluded.relative_path",
                    params![
                        record.capture.id.to_string(),
                        locator.item_id.to_string(),
                        locator.relative_path
                    ],
                )
                .map_err(storage)?;
            }
            tracing::info!(capture = %record.capture.id, "caught up a Capture revision published before a failure");
        }
        checkpoint.apply(&tx)?;
        tx.commit().map_err(storage)?;
        tracing::info!(item = %id, "caught up an entry revision published before a failure");
        Ok(())
    }

    /// The same as `catch_up_item_projection_under_writer`, for one artwork
    /// record: a save that failed after moving the artwork's revision folder
    /// into place leaves its catalog row behind (or missing, for new
    /// artwork). Every artwork write runs this first. The caller holds the
    /// archive writer.
    ///
    /// An unfinished deletion of the same id is finished first, so its files
    /// still on disk are neither brought back here nor left to remove a new
    /// save later.
    pub(crate) fn catch_up_asset_projection_under_writer(
        &self,
        collection: &Path,
        collection_id: CollectionId,
        id: AssetId,
    ) -> Result<()> {
        self.settle_asset_purge_under_writer(id)?;
        let projected: Option<u64> = lock(&self.db)?
            .query_row(
                "SELECT revision FROM assets WHERE id=?",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?;
        let revisions_path = collection
            .join("assets")
            .join(id.to_string())
            .join("revisions");
        let Some(latest) = newer_revision(&revisions_path, projected.unwrap_or(0))? else {
            return Ok(());
        };
        let record = migration_v3::read_asset_revision(collection, collection_id, &latest)?;
        if record.asset.id != id {
            return Err(Error::Storage(
                "schema-3 Asset envelope identity mismatch".into(),
            ));
        }
        let published = ["record.v3.json", "manifest.v3.toml"]
            .into_iter()
            .map(|file| relative(&self.archive, &latest.join(file)))
            .collect::<Result<Vec<_>>>()?;
        let checkpoint = index_checkpoint::PublishedCheckpoint::observe(&self.archive, &published)?;
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        tx.execute(
            "INSERT INTO assets(id,collection_id,revision,record,deleted) VALUES(?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET collection_id=excluded.collection_id,revision=excluded.revision,record=excluded.record,deleted=excluded.deleted",
            params![
                record.asset.id.to_string(),
                record.collection_id.to_string(),
                record.revision.0,
                serde_json::to_string(&record).map_err(storage)?,
                record.deleted
            ],
        )
        .map_err(storage)?;
        checkpoint.apply(&tx)?;
        tx.commit().map_err(storage)?;
        tracing::info!(asset = %id, "caught up an artwork revision published before a failure");
        Ok(())
    }

    pub(crate) fn publish(
        &self,
        item: Item,
        expected: Revision,
        added_evidence: Vec<Evidence>,
    ) -> Result<Item> {
        let _writer = lock(&self.writer)?;
        self.publish_under_writer(item, expected, added_evidence)
    }

    pub(crate) fn publish_under_writer(
        &self,
        item: Item,
        expected: Revision,
        added_evidence: Vec<Evidence>,
    ) -> Result<Item> {
        self.publish_under_writer_internal(item, expected, added_evidence, false)
    }

    /// Complete an already committed Evidence reference after an Item was
    /// removed. The caller must pass the exact current Item; this cannot
    /// change tombstoned inventory or resurrect old operational results.
    pub(crate) fn publish_committed_import_reference_under_writer(
        &self,
        item: Item,
        expected: Revision,
    ) -> Result<Item> {
        self.publish_under_writer_internal(item, expected, vec![], true)
    }

    pub(crate) fn publish_under_writer_internal(
        &self,
        mut item: Item,
        expected: Revision,
        added_evidence: Vec<Evidence>,
        committed_reference_only: bool,
    ) -> Result<Item> {
        item.validate()?;
        let representations = item
            .captures
            .iter()
            .flat_map(|capture| capture.representations.iter())
            .map(|representation| representation.id)
            .collect::<std::collections::HashSet<_>>();
        for evidence in &added_evidence {
            if evidence.item_id != item.id || !representations.contains(&evidence.representation_id)
            {
                return Err(Error::Invalid(
                    "evidence references a representation outside the item compatibility view"
                        .into(),
                ));
            }
            for digest in &evidence.inputs {
                digest.validate()?;
            }
            if let Some(catalog) = &evidence.catalog {
                catalog.provider.validate()?;
                catalog.digest.validate()?;
            }
        }
        // A save that failed after its revision folder was moved into place
        // left the catalog behind; without this, every later save would
        // write that revision number again and be refused until a restart.
        // A caller holding the older revision now gets an ordinary Conflict.
        self.catch_up_item_projection_under_writer(item.id)?;
        let previous = self.item(item.id);
        let (current, item_path) = match previous {
            Ok(previous) => {
                if previous.deleted
                    && item.deleted
                    && (!committed_reference_only
                        || serde_json::to_value(&previous).map_err(storage)?
                            != serde_json::to_value(&item).map_err(storage)?)
                {
                    return Err(Error::Conflict);
                }
                (previous.revision, self.item_path(item.id)?)
            }
            Err(Error::NotFound) => {
                if item_purge::was_purged(&*lock(&self.db)?, item.id)? {
                    return Err(Error::Invalid("This entry was permanently deleted.".into()));
                }
                let dir: String = lock(&self.db)?
                    .query_row(
                        "SELECT path FROM collections WHERE id=?",
                        [item.collection_id.to_string()],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(storage)?
                    .ok_or(Error::NotFound)?;
                (
                    Revision(0),
                    self.archive.join(dir).join("items").join(format!(
                        "{}--{}",
                        slug(&item.title),
                        item.id
                    )),
                )
            }
            Err(e) => return Err(e),
        };
        if current != expected {
            return Err(Error::Conflict);
        }
        {
            let db = lock(&self.db)?;
            // Item revisions do not lock independent capture revisions. Refuse a
            // stale compatibility view rather than overwriting a newer capture.
            for capture in &item.captures {
                let current: Option<String> = db
                    .query_row(
                        "SELECT record FROM captures WHERE id=?",
                        [capture.id.to_string()],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(storage)?;
                if let Some(current) = current {
                    let current: Capture = serde_json::from_str(&current).map_err(storage)?;
                    if serde_json::to_value(&current).map_err(storage)?
                        != serde_json::to_value(capture).map_err(storage)?
                    {
                        return Err(Error::Conflict);
                    }
                }
            }
            reference_index::validate_change(
                &db,
                CollectionGraph {
                    items: vec![item.clone()],
                    captures: item.captures.clone(),
                    assets: item.assets.clone(),
                    ..Default::default()
                },
                item.collection_id,
            )?;
        }
        item.revision = Revision(
            current
                .0
                .checked_add(1)
                .ok_or_else(|| Error::Invalid("revision overflow".into()))?,
        );
        item.updated_at = Utc::now();
        let mut evidence = self.evidence(item.id)?;
        evidence.extend(added_evidence);
        let collection_path = item_path
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| Error::Storage("item path has no collection parent".into()))?;
        let mut publications = Vec::new();
        let mut evidence_references = Vec::new();
        for value in &evidence {
            let converted = archive_v3::EvidenceRecordV3::from_wave1(item.collection_id, value);
            converted.validate()?;
            let canonical = serde_json::to_vec_pretty(&converted).map_err(storage)?;
            evidence_references.push(archive_v3::EvidenceReferenceV3 {
                id: converted.id,
                sha256: Digest::sha256(&canonical).hex,
            });
            let existing = self.committed_evidence_under_writer(
                collection_path,
                item.collection_id,
                converted.id,
            )?;
            match existing {
                Some(existing)
                    if serde_json::to_vec_pretty(&existing).map_err(storage)? == canonical => {}
                Some(_) => {
                    return Err(Error::Storage(format!(
                        "Evidence identity {} conflicts with its immutable body",
                        converted.id
                    )));
                }
                None => publications.push(publish_v3_revision(
                    self,
                    V3RevisionTarget {
                        collection: collection_path,
                        directory_kind: "evidence",
                        entity_id: converted.id.to_string(),
                        collection_id: item.collection_id,
                        expected: Revision(0),
                        revision: Revision(1),
                    },
                    converted,
                    vec![],
                )?),
            }
        }

        let mut asset_records = Vec::new();
        let mut staged_assets = Vec::new();
        for asset in &item.assets {
            self.catch_up_asset_projection_under_writer(
                collection_path,
                item.collection_id,
                asset.id,
            )?;
            let existing: Option<String> = lock(&self.db)?
                .query_row(
                    "SELECT record FROM assets WHERE id=?",
                    [asset.id.to_string()],
                    |row| row.get(0),
                )
                .optional()
                .map_err(storage)?;
            let (expected_asset_revision, changed) = match existing {
                Some(existing) => {
                    let existing: archive_v3::AssetRecordV3 =
                        serde_json::from_str(&existing).map_err(storage)?;
                    if existing.collection_id != item.collection_id {
                        return Err(Error::Storage(
                            "Asset identity cannot move across collections".into(),
                        ));
                    }
                    (
                        existing.revision,
                        serde_json::to_value(&existing.asset).map_err(storage)?
                            != serde_json::to_value(asset).map_err(storage)?,
                    )
                }
                None => (Revision(0), true),
            };
            if changed {
                let revision = Revision(
                    expected_asset_revision
                        .0
                        .checked_add(1)
                        .ok_or_else(|| Error::Invalid("Asset revision overflow".into()))?,
                );
                let record = archive_v3::AssetRecordV3 {
                    collection_id: item.collection_id,
                    revision,
                    asset: asset.clone(),
                    deleted: false,
                    updated_at: item.updated_at,
                    legacy_payloads: asset_legacy_payloads(
                        &self.archive,
                        &self.state,
                        &item_path,
                        asset,
                    )?,
                };
                let payloads =
                    staged_asset_payloads(&self.archive, &self.state, collection_path, asset)?;
                if !payloads.is_empty() {
                    staged_assets.push(asset.id);
                }
                publications.push(publish_v3_revision_with_payloads(
                    self,
                    V3RevisionTarget {
                        collection: collection_path,
                        directory_kind: "assets",
                        entity_id: asset.id.to_string(),
                        collection_id: item.collection_id,
                        expected: expected_asset_revision,
                        revision,
                    },
                    record.clone(),
                    vec![],
                    payloads,
                )?);
                asset_records.push(record);
            }
        }
        let record = RevisionRecord {
            item: item.clone(),
            evidence,
            legacy: None,
        };
        publications.push(publish_v3_revision(
            &self.with_command_result(&item)?,
            V3RevisionTarget {
                collection: collection_path,
                directory_kind: "items",
                entity_id: item.id.to_string(),
                collection_id: item.collection_id,
                expected: current,
                revision: item.revision,
            },
            archive_v3::ItemRecordV3::from(&item),
            evidence_references,
        )?);
        // The catalog rows written below match the archive: a Capture with
        // no row yet is written with the revision number it is published as.
        let mut capture_rows = Vec::with_capacity(item.captures.len());
        for capture in &item.captures {
            let projected = projected_revision(
                &*lock(&self.db)?,
                "captures",
                &capture.id.to_string(),
                capture.collection_id,
            )?;
            if projected == 0 {
                let revision = Revision(capture.revision.0.max(1));
                let capture = Capture {
                    revision,
                    ..capture.clone()
                };
                publications.push(publish_v3_revision(
                    self,
                    V3RevisionTarget {
                        collection: collection_path,
                        directory_kind: "captures",
                        entity_id: capture.id.to_string(),
                        collection_id: capture.collection_id,
                        expected: Revision(0),
                        revision,
                    },
                    archive_v3::CaptureRecordV3 {
                        capture: capture.clone(),
                        legacy_root: None,
                    },
                    vec![],
                )?);
                capture_rows.push(capture);
            } else {
                capture_rows.push(capture.clone());
            }
        }
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        project(&tx, &record, &relative(&self.archive, &item_path)?)?;
        for asset in asset_records {
            tx.execute(
                "INSERT INTO assets(id,collection_id,revision,record,deleted) VALUES(?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET collection_id=excluded.collection_id,revision=excluded.revision,record=excluded.record,deleted=excluded.deleted",
                params![asset.asset.id.to_string(), asset.collection_id.to_string(), asset.revision.0, serde_json::to_string(&asset).map_err(storage)?, asset.deleted],
            )
            .map_err(storage)?;
        }
        for capture in &capture_rows {
            project_capture(&tx, capture)?;
        }
        tx.commit().map_err(storage)?;
        item.captures = capture_rows;
        drop(db);
        for publication in publications {
            finish_v3_publication(self, publication)?;
        }
        for asset_id in staged_assets {
            let staging = self
                .state
                .join("asset-publication")
                .join(asset_id.to_string());
            if staging.try_exists().map_err(storage)? {
                fs::remove_dir_all(&staging).map_err(storage)?;
                sync_directory(
                    staging
                        .parent()
                        .ok_or_else(|| Error::Storage("Asset staging has no parent".into()))?,
                )?;
            }
        }
        Ok(item)
    }
    pub(crate) fn save_activity_record(
        &self,
        user: UserId,
        item: ItemId,
        value: serde_json::Value,
    ) -> Result<()> {
        self.item(item)?;
        let bytes = serde_json::to_string(&value).map_err(storage)?;
        if bytes.len() > 8192 {
            return Err(Error::Invalid("activity too large".into()));
        }
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        tx.execute("INSERT INTO private.activity VALUES (?,?,?) ON CONFLICT(user_id,item_id) DO UPDATE SET record=excluded.record", params![user.to_string(),item.to_string(),bytes]).map_err(storage)?;
        self.record_command(&tx, &())?;
        tx.commit().map_err(storage)
    }
    pub(crate) fn activity_record(&self, user: UserId, item: ItemId) -> Result<serde_json::Value> {
        self.item(item)?;
        let value: Option<String> = lock(&self.db)?
            .query_row(
                "SELECT record FROM private.activity WHERE user_id=? AND item_id=?",
                params![user.to_string(), item.to_string()],
                |r| r.get(0),
            )
            .optional()
            .map_err(storage)?;
        value
            .map(|s| serde_json::from_str(&s).map_err(storage))
            .unwrap_or(Ok(serde_json::json!({})))
    }
}
