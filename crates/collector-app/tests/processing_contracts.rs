use std::collections::BTreeMap;

use chrono::{TimeZone, Utc};
use collector_app::{FrozenProcessingJob, ProviderRequest, ProviderResponse, SnapshotQuery};
use collector_core::{
    ByteLength, CollectionBinding, CollectionId, Digest, ImportId, ModuleId, ObservationId,
    PackageFileFingerprint, PackageFileId, PackageScope, RawJson, SnapshotId, SourceFingerprint,
};

fn games_binding() -> CollectionBinding {
    CollectionBinding::Assigned {
        module: ModuleId("org.junk.games".into()),
    }
}

#[test]
fn processing_job_freezes_source_snapshot_outputs_and_time() {
    let created_at = Utc.with_ymd_and_hms(2026, 9, 11, 1, 2, 3).unwrap();
    let source = PackageScope::Import(ImportId::new());
    let fingerprint = SourceFingerprint::calculate(
        source,
        vec![PackageFileFingerprint {
            id: PackageFileId::new(),
            bytes: ByteLength(6),
            sha256: Digest::sha256(b"source"),
        }],
        None,
        BTreeMap::new(),
    )
    .unwrap();

    let job = FrozenProcessingJob {
        collection_id: CollectionId::new(),
        collection_binding: games_binding(),
        operation: "org.example.stamps.inspect".parse().unwrap(),
        operation_version: 2,
        source,
        source_fingerprint: fingerprint,
        snapshot_id: Some(SnapshotId::new()),
        observation_id: ObservationId::new(),
        selection: RawJson::from_json(r#"{"candidate":"fixed"}"#).unwrap(),
        created_at,
    };
    assert_eq!(job.created_at, created_at);
    assert!(job.validate().is_ok());
    let encoded = serde_json::to_value(&job).unwrap();
    assert_eq!(encoded["collection_binding"]["module"], "org.junk.games");

    let mut legacy = encoded;
    legacy.as_object_mut().unwrap().remove("collection_binding");
    let legacy: FrozenProcessingJob = serde_json::from_value(legacy).unwrap();
    assert!(matches!(
        legacy.collection_binding,
        CollectionBinding::LegacyUnassigned
    ));
    assert!(legacy.validate().is_err());
}

#[test]
fn provider_and_snapshot_queries_are_source_bound_and_path_free() {
    let collection_id = CollectionId::new();
    let snapshot = SnapshotQuery {
        collection_id,
        snapshot_id: SnapshotId::new(),
    };
    let request = ProviderRequest {
        collection_id,
        provider: ModuleId("org.example.catalog".into()),
        operation: "org.example.catalog.lookup".parse().unwrap(),
        source_fingerprint: None,
        query: RawJson::from_json(r#"{"disc":"abc"}"#).unwrap(),
        maximum_response_bytes: 1024,
    };
    assert_eq!(snapshot.collection_id, collection_id);
    assert!(request.validate().is_ok());
    assert!(!serde_json::to_string(&request).unwrap().contains("path"));

    let response = ProviderResponse {
        media_type: "application/json".into(),
        bytes: b"{}".to_vec(),
        digest: Digest::sha256(b"{}"),
        parsed_observation: RawJson::from_json("{}").unwrap(),
        limitations: vec![],
    };
    assert!(response.validate(2).is_ok());
    assert!(response.validate(1).is_err());

    let oversized_parsed = ProviderResponse {
        parsed_observation: RawJson::from_json(format!(
            r#"{{"value":"{}"}}"#,
            "x".repeat(1024 * 1024)
        ))
        .unwrap(),
        ..response.clone()
    };
    assert!(oversized_parsed.validate(2).is_err());

    let unsafe_limitation = ProviderResponse {
        limitations: vec!["unsafe\0text".into()],
        ..response
    };
    assert!(unsafe_limitation.validate(2).is_err());
}

#[test]
fn provider_acquisition_does_not_invent_a_file_source() {
    use collector_app::{FrozenAcquisitionJob, FrozenJobInput};
    let acquisition = FrozenJobInput::Acquisition(FrozenAcquisitionJob {
        collection_binding: games_binding(),
        request: ProviderRequest {
            collection_id: CollectionId::new(),
            provider: ModuleId("org.example.catalog".into()),
            operation: "org.example.catalog.fetch".parse().unwrap(),
            source_fingerprint: None,
            query: RawJson::from_json(r#"{"snapshot":"edition-1"}"#).unwrap(),
            maximum_response_bytes: 512 * 1024 * 1024,
        },
        item_id: None,
        snapshot_id: SnapshotId::new(),
        created_at: Utc.with_ymd_and_hms(2026, 9, 11, 1, 2, 3).unwrap(),
    });
    acquisition.validate().unwrap();
    let encoded = serde_json::to_string(&acquisition).unwrap();
    let decoded: FrozenJobInput = serde_json::from_str(&encoded).unwrap();
    assert_eq!(serde_json::to_string(&decoded).unwrap(), encoded);
    let response = ProviderResponse {
        media_type: "application/json".into(),
        bytes: b"{}".to_vec(),
        digest: Digest::sha256(b"{}"),
        parsed_observation: RawJson::from_json("{}").unwrap(),
        limitations: vec![],
    };
    assert!(
        response.validate(512 * 1024 * 1024).is_err(),
        "catalog-sized buffering must use the stream port"
    );
}

#[test]
fn unmeasured_file_checks_do_not_advertise_a_zero_percent_counter() {
    use collector_app::{JobProgressKind, JobRecord, JobView};
    use collector_core::{JobId, JobState, UserId};
    let now = Utc.with_ymd_and_hms(2026, 10, 9, 0, 0, 0).unwrap();
    let record = JobRecord {
        id: JobId::new(),
        user_id: UserId::new(),
        collection_id: None,
        item_id: None,
        kind: "processing_operation".into(),
        state: JobState::Running,
        phase: "checking_accuraterip".into(),
        completed_units: 0,
        total_units: 999,
        attempt: 1,
        created_at: now,
        updated_at: now,
        error: None,
        limitation: None,
        result: None,
    };
    let view = JobView::from(record.clone());
    assert_eq!(view.progress_kind, JobProgressKind::Indeterminate);
    assert_eq!(
        serde_json::to_value(view).unwrap()["progress_kind"],
        "indeterminate"
    );
    let mut measured = record.clone();
    measured.kind = "music_derivative".into();
    assert_eq!(
        JobView::from(measured).progress_kind,
        JobProgressKind::Measured
    );
    let mut finished = record;
    finished.state = JobState::Completed;
    finished.completed_units = finished.total_units;
    assert_eq!(
        JobView::from(finished).progress_kind,
        JobProgressKind::Measured
    );
}

#[test]
fn shared_acquisition_and_response_identity_preserve_meaningful_boundaries() {
    use collector_app::{
        FrozenAcquisitionJob, SnapshotRecord, acquisition_key, snapshot_response_key,
    };
    use collector_core::ItemId;
    let mut frozen = FrozenAcquisitionJob {
        collection_binding: games_binding(),
        request: ProviderRequest {
            collection_id: CollectionId::new(),
            provider: ModuleId("org.junk.providers.musicbrainz".into()),
            operation: "org.junk.providers.musicbrainz.acquire".parse().unwrap(),
            source_fingerprint: None,
            query: RawJson::from_json(r#"{"kind":"disc_id","disc_id":"abc","refresh":true}"#)
                .unwrap(),
            maximum_response_bytes: 1024,
        },
        item_id: None,
        snapshot_id: SnapshotId::new(),
        created_at: Utc::now(),
    };
    let first = acquisition_key(&frozen).unwrap();
    frozen.snapshot_id = SnapshotId::new();
    frozen.item_id = Some(ItemId::new());
    frozen.created_at += chrono::Duration::days(1);
    frozen.request.query =
        RawJson::from_json(r#"{"refresh":false,"disc_id":"abc","kind":"disc_id"}"#).unwrap();
    assert_eq!(first, acquisition_key(&frozen).unwrap());
    frozen.request.maximum_response_bytes += 1;
    assert_ne!(first, acquisition_key(&frozen).unwrap());
    let mut record = SnapshotRecord {
        acquisition_key: Some(first),
        id: SnapshotId::new(),
        collection_id: frozen.request.collection_id,
        provider: frozen.request.provider,
        media_type: "application/json".into(),
        bytes: ByteLength(0),
        digest: Digest::sha256(b""),
        parsed_observation: RawJson::from_json(r#"{"outcome":"no_data","parser_version":1}"#)
            .unwrap(),
        created_at: Utc::now(),
    };
    let no_data = snapshot_response_key(&record).unwrap();
    record.id = SnapshotId::new();
    record.created_at += chrono::Duration::days(1);
    assert_eq!(no_data, snapshot_response_key(&record).unwrap());
    for interpretation in [
        r#"{"outcome":"data","parser_version":1}"#,
        r#"{"outcome":"no_data","parser_version":2}"#,
    ] {
        record.parsed_observation = RawJson::from_json(interpretation).unwrap();
        assert_ne!(no_data, snapshot_response_key(&record).unwrap());
    }
}

#[test]
fn catalog_entry_and_candidate_observation_share_the_same_size_bound() {
    use collector_app::ParsedCatalogSnapshot;
    use collector_core::{
        MAX_CATALOG_ENTRY_BYTES, MAX_METADATA_CANDIDATE_OBSERVATION_BYTES, MatchStrength,
        MetadataCandidateIdentity, MetadataCandidateObservation, MetadataText,
    };

    assert_eq!(
        MAX_CATALOG_ENTRY_BYTES,
        MAX_METADATA_CANDIDATE_OBSERVATION_BYTES
    );

    // Payload larger than the old 64 KiB cap but within the shared 512 KiB bound.
    let large_payload = format!(r#"{{"pad":"{}"}}"#, "x".repeat(128 * 1024));
    assert!(large_payload.len() > 64 * 1024);
    assert!(large_payload.len() <= MAX_CATALOG_ENTRY_BYTES);
    let large_json = RawJson::from_json(&large_payload).unwrap();

    let parsed = ParsedCatalogSnapshot {
        observation: RawJson::from_json(r#"{"ok":true}"#).unwrap(),
        entries: vec![large_json.clone()],
    };
    parsed.validate().unwrap();

    let candidate = MetadataCandidateObservation {
        identity: MetadataCandidateIdentity {
            provider: ModuleId("org.junk.providers.musicbrainz".into()),
            provider_record_id: "release-1".into(),
            provider_record_version: Some("1".into()),
        },
        provider_priority: 20,
        strength: MatchStrength::Identifier,
        complete_identity: true,
        title: MetadataText {
            value: "10".into(),
            language: None,
        },
        subtitle: Some(MetadataText {
            value: "Mrs. GREEN APPLE".into(),
            language: None,
        }),
        artwork: None,
        observation: large_json,
    };
    candidate.validate().unwrap();

    // Payload exceeding the shared bound is rejected at both stages.
    let oversized_payload = format!(r#"{{"pad":"{}"}}"#, "x".repeat(MAX_CATALOG_ENTRY_BYTES));
    let oversized_json = RawJson::from_json(&oversized_payload).unwrap();
    let oversized_parsed = ParsedCatalogSnapshot {
        observation: RawJson::from_json(r#"{"ok":true}"#).unwrap(),
        entries: vec![oversized_json.clone()],
    };
    assert!(oversized_parsed.validate().is_err());

    let mut oversized_candidate = candidate;
    oversized_candidate.observation = oversized_json;
    assert!(oversized_candidate.validate().is_err());
}
