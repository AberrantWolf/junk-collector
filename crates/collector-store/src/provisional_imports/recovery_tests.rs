//! An import's publication picking up records an earlier attempt, or an
//! earlier release, already put in the archive.

use super::*;
use collector_app::{
    CollectionService, CommandContext, CreateCollectionCommand, CreateImportCommand,
    ImportSourceSummary, ReviewImportCommand,
};
use std::sync::Arc;

fn context() -> CommandContext {
    CommandContext::new(TransactionId::new().to_string()).unwrap()
}

struct Fixture {
    _root: tempfile::TempDir,
    archive: PathBuf,
    state: PathBuf,
    store: Arc<Store>,
    service: CollectionService,
    actor: Principal,
    collection: CollectionId,
    entry: ItemId,
}

fn fixture() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let (archive, state) = (root.path().join("archive"), root.path().join("state"));
    let store = Arc::new(Store::open(&archive, &state).unwrap());
    store
        .create_user("owner", "a long test password", true)
        .unwrap();
    let session = store
        .login("owner", "a long test password", "setup")
        .unwrap()
        .1;
    let actor = session.principal.clone();
    let service = CollectionService::new(
        store.clone(),
        Arc::new(collector_modules::Registry::builtins()),
    );
    let collection = service
        .create_collection(
            &session,
            CreateCollectionCommand {
                name: "Music".into(),
                module: ModuleId("org.junk.music".into()),
            },
            &context(),
        )
        .unwrap()
        .id;
    let entry = Catalog::save(
        store.as_ref(),
        Item {
            purchase_orders: vec![],
            lifecycle: Default::default(),
            id: ItemId::new(),
            collection_id: collection,
            revision: Revision(0),
            title: "Album".into(),
            subtitle: String::new(),
            identity_link: ItemIdentityLink::None,
            domain: ModuleData {
                module: ModuleId("org.junk.music".into()),
                schema_version: 1,
                payload: RawJson::from_value(serde_json::json!({})),
            },
            identity: IdentityState::Unidentified,
            translations: vec![],
            identifiers: vec![],
            specimens: vec![],
            wishlist: false,
            captures: vec![],
            assets: vec![],
            metadata: MetadataState::default(),
            deleted: false,
            updated_at: Utc::now(),
        },
        Revision(0),
    )
    .unwrap()
    .id;
    Fixture {
        _root: root,
        archive,
        state,
        store,
        service,
        actor,
        collection,
        entry,
    }
}

impl Fixture {
    /// An import into the entry, staged and reviewed, not yet published.
    fn reviewed_import(&self) -> ImportId {
        let created = self
            .service
            .create_provisional_import(
                &self.actor,
                CreateImportCommand {
                    collection_id: self.collection,
                    source: ImportSourceSummary {
                        kind: ImportSourceKind::Browser,
                        label: None,
                        package_name: "disc".into(),
                    },
                    files: vec![collector_app::UploadFile {
                        visibility: Default::default(),
                        name: "disc.bin".into(),
                        bytes: ByteLength(4),
                        sha256: None,
                    }],
                    association: CaptureAssociation::default(),
                    expected_item_revision: None,
                },
                &context(),
            )
            .unwrap();
        self.service
            .stage_provisional_import_chunk(&self.actor, created.id, 0, 0, b"data")
            .unwrap();
        let analyzed = self
            .service
            .provisional_import(&self.actor, created.id)
            .unwrap();
        let entry = self.store.item(self.entry).unwrap();
        self.service
            .review_provisional_import(
                &self.actor,
                created.id,
                ReviewImportCommand {
                    expected_revision: analyzed.revision,
                    identity: ImportIdentityDecision::Unidentified,
                    association: CaptureAssociation {
                        item_id: Some(self.entry),
                        ..Default::default()
                    },
                    expected_item_revision: Some(entry.revision),
                },
                &context(),
            )
            .unwrap()
            .id
    }

    fn publish(&self, import: ImportId) {
        self.service
            .enqueue_import_publication(&self.actor, import, &context())
            .unwrap();
        while self.service.run_next_job("publication").unwrap() {}
        assert_eq!(
            self.store.import_record(import).unwrap().view.phase,
            ImportPhase::Published
        );
    }

    fn collection_path(&self) -> PathBuf {
        // The store's own archive path, not the folder name the test opened:
        // on Linux the store works through a handle to the opened folder
        // (`/proc/self/fd/N/.`), and publishing strips that exact path off the
        // front of this one.
        collection_path(
            &lock(&self.store.db).unwrap(),
            &self.store.archive,
            self.collection,
        )
        .unwrap()
    }

    /// Publishes `evidence` as its own revision, the way the import does,
    /// with or without its catalog row.
    fn publish_evidence(&self, evidence: &archive_v3::EvidenceRecordV3, catalog_row: bool) {
        let _writer = lock(&self.store.writer).unwrap();
        let collection = self.collection_path();
        let publication = publish_v3_revision(
            &self.store,
            V3RevisionTarget {
                collection: &collection,
                directory_kind: "evidence",
                entity_id: evidence.id.to_string(),
                collection_id: evidence.collection_id,
                expected: Revision(0),
                revision: Revision(1),
            },
            evidence.clone(),
            vec![],
        )
        .unwrap();
        if catalog_row {
            let mut db = lock(&self.store.db).unwrap();
            let tx = db.transaction().unwrap();
            project_evidence_record(&tx, evidence).unwrap();
            tx.commit().unwrap();
        }
        finish_v3_publication(&self.store, publication).unwrap();
    }

    fn catalog_evidence(&self, id: EvidenceId) -> Option<archive_v3::EvidenceRecordV3> {
        lock(&self.store.db)
            .unwrap()
            .query_row(
                "SELECT record FROM evidence WHERE id=?",
                [id.to_string()],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .unwrap()
            .map(|record| serde_json::from_str(&record).unwrap())
    }

    /// The Evidence the entry's latest archive revision lists.
    fn listed(&self) -> Vec<EvidenceId> {
        let revisions = self
            .collection_path()
            .join("items")
            .join(self.entry.to_string())
            .join("revisions");
        let mut found = directories(&revisions).unwrap();
        found.sort();
        migration_v3::read_item(found.last().unwrap(), self.collection)
            .unwrap()
            .1
            .into_iter()
            .map(|reference| reference.id)
            .collect()
    }
}

/// The integrity record an import would publish, as an older release with
/// version "0.0.0" would have written it.
fn older_release_record(store: &Store, import: ImportId) -> archive_v3::EvidenceRecordV3 {
    let record = store.import_record(import).unwrap();
    archive_v3::EvidenceRecordV3 {
        id: EvidenceId(import.0),
        collection_id: record.view.collection_id,
        item_id: record.view.association.item_id,
        representation_ids: vec![record.view.representation_id],
        kind: EvidenceKind::Integrity,
        outcome: EvidenceOutcome::Passed,
        inputs: import_publication_files(&record)
            .unwrap()
            .iter()
            .map(|file| file.digest.clone())
            .collect(),
        implementation: "collector-store staged copy and destination reread".into(),
        implementation_version: "0.0.0".into(),
        catalog: None,
        details: serde_json::json!({
            "claim":"destination bytes equal staged source bytes; no catalog verification asserted"
        }),
        created_at: record.view.created_at,
    }
}

/// A Retry after an upgrade finds the import's integrity record written by
/// the older release (with its catalog row, or stopped before it) and
/// reuses it, bytes untouched, instead of failing on the version number.
#[test]
fn an_older_release_integrity_record_is_reused_by_the_import() {
    for catalog_row in [true, false] {
        let fixture = fixture();
        let import = fixture.reviewed_import();
        let older = older_release_record(&fixture.store, import);
        fixture.publish_evidence(&older, catalog_row);
        let folder = fixture
            .collection_path()
            .join("evidence")
            .join(older.id.to_string())
            .join("revisions");
        let bytes = |path: &Path| {
            let mut revisions = directories(path).unwrap();
            revisions.sort();
            revisions
                .iter()
                .map(|revision| fs::read(revision.join("record.v3.json")).unwrap())
                .collect::<Vec<_>>()
        };
        let before = bytes(&folder);

        fixture.publish(import);

        assert_eq!(bytes(&folder), before, "the older record's bytes are kept");
        assert_eq!(
            fixture
                .catalog_evidence(older.id)
                .unwrap()
                .implementation_version,
            "0.0.0"
        );
        assert!(fixture.listed().contains(&older.id));
        fixture.store.reindex().unwrap();
        let Fixture {
            archive,
            state,
            store,
            service,
            _root,
            ..
        } = fixture;
        drop(service);
        drop(store);
        Store::open(&archive, &state).unwrap();
    }
}

/// A rebuild keeps unlisted Evidence whose file sets all belong to the
/// entry's own Captures, and the entry's next save lists it. Unlisted
/// Evidence naming other files is left out of the catalog but kept in the
/// archive. Neither stops a rebuild or a start.
#[test]
fn a_rebuild_keeps_unlisted_evidence_only_for_the_entrys_own_files() {
    let fixture = fixture();
    let import = fixture.reviewed_import();
    fixture.publish(import);
    let own = fixture
        .store
        .import_record(import)
        .unwrap()
        .view
        .representation_id;
    let unlisted = |representation_ids| archive_v3::EvidenceRecordV3 {
        id: EvidenceId::new(),
        collection_id: fixture.collection,
        item_id: Some(fixture.entry),
        representation_ids,
        kind: EvidenceKind::Integrity,
        outcome: EvidenceOutcome::Passed,
        inputs: vec![Digest::sha256(b"data")],
        implementation: "test".into(),
        implementation_version: "1".into(),
        catalog: None,
        details: serde_json::json!({}),
        created_at: Utc::now(),
    };
    let kept = unlisted(vec![own]);
    let foreign = unlisted(vec![own, RepresentationId::new()]);
    fixture.publish_evidence(&kept, false);
    fixture.publish_evidence(&foreign, false);

    fixture.store.reindex().unwrap();

    assert!(fixture.catalog_evidence(kept.id).is_some());
    assert!(fixture.catalog_evidence(foreign.id).is_none());
    let foreign_folder = fixture
        .collection_path()
        .join("evidence")
        .join(foreign.id.to_string());
    assert!(
        foreign_folder.join("revisions").exists(),
        "kept in the archive"
    );

    let mut entry = fixture.store.item(fixture.entry).unwrap();
    entry.title = "Album, renamed".into();
    Catalog::save(fixture.store.as_ref(), entry.clone(), entry.revision).unwrap();
    let listed = fixture.listed();
    assert!(listed.contains(&kept.id));
    assert!(!listed.contains(&foreign.id));

    let Fixture {
        archive,
        state,
        store,
        service,
        collection,
        _root,
        ..
    } = fixture;
    drop(service);
    drop(store);
    let reopened = Store::open(&archive, &state).unwrap();
    reopened.reindex().unwrap();
    // Build the path again from the reopened store. On Linux the closed
    // store's path went through its own folder handle, which is now closed,
    // and another test may already have been given that handle's number.
    let foreign_folder =
        collection_path(&lock(&reopened.db).unwrap(), &reopened.archive, collection)
            .unwrap()
            .join("evidence")
            .join(foreign.id.to_string());
    assert!(foreign_folder.join("revisions").exists());
}
