use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use collector_app::{
    AuthenticatedPrincipal, Catalog, CommandContext, CreateCollectionCommand, CredentialKind,
    JobPort, JobSpec,
};
use collector_client::Pairing;
use collector_core::*;
use collector_server::*;
use collector_store::{Store, UploadFile};
use std::sync::Arc;
use tower::ServiceExt;

#[path = "../../../test-support/encoders.rs"]
mod encoders;

struct AbsentFixtureModule;
struct StampWebFixtureModule;
impl collector_modules::CollectionModule for AbsentFixtureModule {
    fn descriptor(&self) -> collector_modules::ModuleDescriptor {
        collector_modules::ModuleDescriptor {
            supports_listening: false,
            id: ModuleId("org.example.absent".into()),
            schema_version: 8,
            display_name: "Temporary absent fixture".into(),
            collection_type_label: "Temporary fixtures".into(),
            metadata_terms: collector_modules::metadata_terms("unknown"),
            fields: vec![],
            capabilities: vec![],
        }
    }
    fn validate_current(&self, _data: &ModuleData) -> collector_modules::ModuleResult<()> {
        Ok(())
    }
    fn apply_edit(
        &self,
        current: &ModuleData,
        _edit: &RawJson,
    ) -> collector_modules::ModuleResult<ModuleData> {
        Ok(current.clone())
    }
    fn validate_metadata_overrides(
        &self,
        _overrides: &ModuleData,
    ) -> collector_modules::ModuleResult<()> {
        Ok(())
    }
    fn validate_operation_result(
        &self,
        _capability: &collector_modules::CapabilityId,
        _result: &RawJson,
    ) -> collector_modules::ModuleResult<()> {
        Ok(())
    }
    fn present(
        &self,
        _data: &ModuleData,
    ) -> collector_modules::ModuleResult<collector_modules::ModulePresentation> {
        Ok(Default::default())
    }
}
impl collector_modules::CollectionModule for StampWebFixtureModule {
    fn descriptor(&self) -> collector_modules::ModuleDescriptor {
        use collector_modules::{DomainFieldDescriptor, DomainFieldKind, ModuleDescriptor};
        ModuleDescriptor {
            supports_listening: false,
            id: ModuleId("org.example.stamps".into()),
            schema_version: 1,
            display_name: "Stamp fixture module".into(),
            collection_type_label: "Postage stamps".into(),
            metadata_terms: collector_modules::metadata_terms("unknown"),
            fields: vec![
                DomainFieldDescriptor {
                    key: "denomination".into(),
                    label: "Denomination".into(),
                    required: true,
                    editable: true,
                    kind: DomainFieldKind::Integer {
                        minimum: 1,
                        maximum: 10_000,
                    },
                },
                DomainFieldDescriptor {
                    key: "unit".into(),
                    label: "Currency unit".into(),
                    required: true,
                    editable: true,
                    kind: DomainFieldKind::Text { maximum_bytes: 16 },
                },
                DomainFieldDescriptor {
                    key: "perforations".into(),
                    label: "Perforation observations".into(),
                    required: false,
                    editable: false,
                    kind: DomainFieldKind::Structured,
                },
            ],
            capabilities: vec![],
        }
    }
    fn validate_current(&self, data: &ModuleData) -> collector_modules::ModuleResult<()> {
        let value = data
            .payload
            .value()
            .map_err(|error| collector_modules::ModuleError::Invalid(error.to_string()))?;
        if value["denomination"]
            .as_u64()
            .is_some_and(|value| (1..=10_000).contains(&value))
            && value["unit"]
                .as_str()
                .is_some_and(|value| !value.is_empty() && value.len() <= 16)
        {
            Ok(())
        } else {
            Err(collector_modules::ModuleError::Invalid(
                "valid denomination and currency unit are required".into(),
            ))
        }
    }
    fn apply_edit(
        &self,
        current: &ModuleData,
        edit: &RawJson,
    ) -> collector_modules::ModuleResult<ModuleData> {
        let mut value = current
            .payload
            .value()
            .map_err(|error| collector_modules::ModuleError::Invalid(error.to_string()))?;
        let patch = edit
            .value()
            .map_err(|error| collector_modules::ModuleError::Invalid(error.to_string()))?;
        let patch = patch.as_object().ok_or_else(|| {
            collector_modules::ModuleError::Invalid("stamp patch must be an object".into())
        })?;
        if patch
            .keys()
            .any(|key| key != "denomination" && key != "unit")
        {
            return Err(collector_modules::ModuleError::Invalid(
                "unknown stamp field".into(),
            ));
        }
        let object = value.as_object_mut().ok_or_else(|| {
            collector_modules::ModuleError::Invalid("stamp data must be an object".into())
        })?;
        for (key, field) in patch {
            object.insert(key.clone(), field.clone());
        }
        let result = ModuleData {
            module: current.module.clone(),
            schema_version: current.schema_version,
            payload: RawJson::from_value(value),
        };
        self.validate_current(&result)?;
        Ok(result)
    }
    fn validate_metadata_overrides(
        &self,
        _overrides: &ModuleData,
    ) -> collector_modules::ModuleResult<()> {
        Ok(())
    }
    fn validate_operation_result(
        &self,
        _capability: &collector_modules::CapabilityId,
        _result: &RawJson,
    ) -> collector_modules::ModuleResult<()> {
        Ok(())
    }
    fn present(
        &self,
        data: &ModuleData,
    ) -> collector_modules::ModuleResult<collector_modules::ModulePresentation> {
        self.validate_current(data)?;
        let value = data.payload.value().unwrap();
        Ok(collector_modules::ModulePresentation {
            module_id: data.module.0.clone(),
            schema_version: data.schema_version,
            available: true,
            fields: vec![collector_modules::PresentationText {
                label: "Denomination".into(),
                value: format!(
                    "{} {}",
                    value["denomination"],
                    value["unit"].as_str().unwrap()
                ),
            }],
            ..Default::default()
        })
    }
}
fn command() -> CommandContext {
    CommandContext::new(TransactionId::new().to_string()).unwrap()
}
fn typed_collection(name: &str) -> CreateCollectionCommand {
    CreateCollectionCommand {
        name: name.into(),
        module: ModuleId("org.junk.music".into()),
    }
}
fn test_authentication(principal: &Principal) -> AuthenticatedPrincipal {
    AuthenticatedPrincipal {
        principal: principal.clone(),
        credential_kind: CredentialKind::TestLocal,
        authenticated_at: chrono::Utc::now(),
    }
}
/// For tests about something else that also meet a refusal: someone who can
/// see the collection but whose role doesn't allow the action is told so.
/// The rule itself is tested in
/// `viewer_item_dto_omits_private_fields_and_admin_without_grant_is_denied`,
/// `direct_grant_api_matches_owner_policy_and_removal_is_immediate` and
/// `viewer_media_follows_the_role_and_revocation_answers_as_missing`.
fn assert_role_refused(status: StatusCode) {
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "a role that doesn't allow this is told so"
    );
}
fn state() -> (tempfile::TempDir, AppState) {
    let root = tempfile::tempdir().unwrap();
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    (root, state_for_store(store))
}
fn state_for_store(store: Arc<Store>) -> AppState {
    let id = store.server_id().unwrap();
    let mut state = AppState::new(
        store,
        Pairing {
            server_id: id,
            certificate_pem: String::new(),
            certificate_sha256: String::new(),
            endpoints: vec![],
        },
    );
    // This fixture explicitly exercises a direct-media listener. Public refusal
    // is covered by the distinct production listener tests.
    state.direct_media = true;
    state.allowed_origins = Arc::new(vec!["https://collector.example".into()]);
    state
}
#[tokio::test]
async fn public_surface_matrix_ignores_spoofed_proxy_headers() {
    for curation in [false, true] {
        for admin in [false, true] {
            let (_root, mut state) = state();
            state.exposure = Exposure {
                public_curation: curation,
                public_administration: admin,
            };
            let app = router(state);
            for (path, enabled) in [
                ("/pair", true),
                ("/review", curation || admin),
                ("/curation.js", curation || admin),
                // The old Curate and Administration pages are gone; their
                // places are Review and Settings.
                ("/curate", false),
                ("/admin", false),
                ("/administration.js", admin),
            ] {
                let response = app
                    .clone()
                    .oneshot(
                        Request::builder()
                            .uri(path)
                            .header("x-forwarded-for", "127.0.0.1")
                            .header("forwarded", "for=127.0.0.1")
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(
                    response.status(),
                    if enabled {
                        StatusCode::OK
                    } else {
                        StatusCode::NOT_FOUND
                    },
                    "{path} curation={curation}, admin={admin}"
                );
            }
            let mail_setup = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri("/api/v1/mail/setup")
                        .header("x-forwarded-for", "127.0.0.1")
                        .header("forwarded", "for=127.0.0.1")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                mail_setup.status(),
                if admin {
                    StatusCode::UNAUTHORIZED
                } else {
                    StatusCode::NOT_FOUND
                }
            );
            for (method, path, enabled) in [
                ("POST", "/api/v1/mail/setup/folders", admin),
                (
                    "GET",
                    "/api/v1/mail/profiles/example/folders",
                    curation || admin,
                ),
            ] {
                let response = app
                    .clone()
                    .oneshot(
                        Request::builder()
                            .method(method)
                            .uri(path)
                            .header("origin", "https://collector.example")
                            .header("x-forwarded-for", "127.0.0.1")
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(
                    response.status(),
                    if enabled {
                        StatusCode::UNAUTHORIZED
                    } else {
                        StatusCode::NOT_FOUND
                    },
                    "{path} curation={curation}, admin={admin}"
                );
            }
            let discovery = app.clone().oneshot(Request::builder()
                .method("POST").uri("/api/v1/intake-discoveries")
                .header("origin", "https://collector.example")
                .header("x-forwarded-for", "127.0.0.1")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"collection_id":"00000000-0000-4000-8000-000000000001","files":[]}"#)).unwrap()).await.unwrap();
            assert_eq!(
                discovery.status(),
                if curation || admin {
                    StatusCode::UNAUTHORIZED
                } else {
                    StatusCode::NOT_FOUND
                }
            );
            let preview = app.clone().oneshot(Request::builder()
                .uri("/api/v1/items/00000000-0000-4000-8000-000000000001/metadata/artwork/00000000-0000-4000-8000-000000000002/12345/thumbnail")
                .header("x-forwarded-for", "127.0.0.1")
                .header("forwarded", "for=127.0.0.1")
                .body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(
                preview.status(),
                if curation || admin {
                    StatusCode::UNAUTHORIZED
                } else {
                    StatusCode::NOT_FOUND
                }
            );
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/v1/admin/collections")
                        .header("origin", "https://collector.example")
                        .header("content-type", "application/json")
                        .body(Body::from(
                            "{\"name\":\"Test\",\"module\":\"org.junk.music\"}",
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                if admin {
                    StatusCode::UNAUTHORIZED
                } else {
                    StatusCode::NOT_FOUND
                }
            );
            let response = app
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(format!(
                            "/api/v1/items/{}/captures/{}/music-tracks/1/prepare",
                            ItemId::new(),
                            CaptureId::new()
                        ))
                        .header("x-forwarded-for", "127.0.0.1")
                        .header("forwarded", "for=127.0.0.1")
                        .header("origin", "https://collector.example")
                        .header("content-type", "application/json")
                        .body(Body::from(format!(
                            "{{\"source_representation_id\":\"{}\",\"profile\":{{\"codec\":\"flac\"}}}}",
                            RepresentationId::new()
                        )))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                if curation || admin {
                    StatusCode::UNAUTHORIZED
                } else {
                    StatusCode::NOT_FOUND
                }
            );
        }
    }
}

#[tokio::test]
async fn authenticated_descriptors_drive_third_module_create_edit_browse_and_reindex() {
    let root = tempfile::tempdir().unwrap();
    let store =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let user = store
        .create_user("stamp-owner", "a long stamp owner password", true)
        .unwrap();
    let actor = Principal {
        user_id: user,
        administrator: true,
        device_id: None,
    };
    let mut registry = collector_modules::Registry::builtins();
    registry.register(Box::new(StampWebFixtureModule)).unwrap();
    let id = store.server_id().unwrap();
    let mut state = AppState::new_with_registry(
        store.clone(),
        Pairing {
            server_id: id,
            certificate_pem: String::new(),
            certificate_sha256: String::new(),
            endpoints: vec![],
        },
        Arc::new(registry),
    );
    state.exposure.public_curation = true;
    state.allowed_origins = Arc::new(vec!["https://collector.example".into()]);
    let collection = state
        .service
        .create_collection(
            &test_authentication(&actor),
            CreateCollectionCommand {
                name: "Stamp album".into(),
                module: ModuleId("org.example.stamps".into()),
            },
            &command(),
        )
        .unwrap();
    let (token, _) = store.issue_session(user, "browser").unwrap();
    let app = router(state);

    let unauthenticated = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/collection-types")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);
    let descriptors = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/collection-types")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(descriptors.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(descriptors.into_body(), 64 * 1024)
        .await
        .unwrap();
    let descriptors: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let stamps = descriptors
        .as_array()
        .unwrap()
        .iter()
        .find(|value| value["id"] == "org.example.stamps")
        .unwrap();
    assert_eq!(stamps["collection_type_label"], "Postage stamps");
    assert_eq!(stamps["fields"][0]["kind"]["type"], "integer");
    assert_eq!(stamps["fields"][2]["editable"], false);

    let item_id = ItemId::new();
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/items/{item_id}"))
                .header("authorization", format!("Bearer {token}"))
                .header("origin", "https://collector.example")
                .header("idempotency-key", "third-module-web-edit")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&serde_json::json!({
                        "edit": {
                            "collection_id": collection.id,
                            "title": "Blue definitive",
                            "subtitle": "Perforated issue",
                                                        "domain_edit": {
                                "module": "org.example.stamps",
                                "fields": {"denomination":20,"unit":"cents"}
                            },
                            "identity": "unidentified",
                            "translations": [],
                            "identifiers": [],
                            "wishlist": false
                        },
                        "expected_revision": 0
                    }))
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let presented: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(presented["domain"]["payload"]["denomination"], 20);
    assert_eq!(presented["content_permissions"]["can_edit"], true);
    assert_eq!(
        presented["presentation"]["fields"][0]["label"],
        "Denomination"
    );

    store.reindex().unwrap();
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/items?collection_id={}", collection.id))
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let page: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(page["items"][0]["domain"]["module"], "org.example.stamps");
    assert_eq!(page["items"][0]["domain"]["payload"]["unit"], "cents");

    let rejected = app
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/items/{}", ItemId::new()))
                .header("authorization", format!("Bearer {token}"))
                .header("origin", "https://collector.example")
                .header("idempotency-key", "third-module-invalid-edit")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&serde_json::json!({
                        "edit": {
                            "collection_id": collection.id,
                            "title": "Invalid",
                            "subtitle": "",
                                                        "domain_edit": {"module":"org.example.stamps","fields":{"denomination":"twenty","unit":"cents"}},
                            "identity": "unidentified",
                            "translations": [],
                            "identifiers": [],
                            "wishlist": false
                        },
                        "expected_revision": 0
                    }))
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rejected.status(), StatusCode::BAD_REQUEST);
}

struct CaptureProjectionPause {
    reached: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    resume: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

impl collector_store::PublicationFaultInjector for CaptureProjectionPause {
    fn check(&self, point: collector_store::PublicationFaultPoint) -> Result<()> {
        if point == collector_store::PublicationFaultPoint::ProjectionWriting
            && let Some(reached) = self.reached.lock().unwrap().take()
        {
            reached
                .send(())
                .map_err(|_| Error::Unavailable("test request dropped".into()))?;
            self.resume
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(5))
                .map_err(|_| {
                    Error::Unavailable("test request did not resume publication".into())
                })?;
        }
        Ok(())
    }
}

#[tokio::test]
async fn guided_ingest_routes_resolve_inbox_intent_replay_and_private_history() {
    let root = tempfile::tempdir().unwrap();
    let (reached, projection_writing) = tokio::sync::oneshot::channel();
    let (resume, resume_projection) = std::sync::mpsc::channel();
    let store = Store::open_with_publication_fault(
        root.path().join("archive"),
        root.path().join("state"),
        Arc::new(CaptureProjectionPause {
            reached: std::sync::Mutex::new(Some(reached)),
            resume: std::sync::Mutex::new(resume_projection),
        }),
    )
    .unwrap();
    let mut state = state_for_store(Arc::new(store));
    state.exposure.public_curation = true;
    let owner = state
        .store
        .create_user("guided-owner", "a long owner password", true)
        .unwrap();
    let stranger = state
        .store
        .create_user("guided-stranger", "a long stranger password", true)
        .unwrap();
    let actor = Principal {
        user_id: owner,
        administrator: true,
        device_id: None,
    };
    let collection = state
        .service
        .create_collection(
            &test_authentication(&actor),
            typed_collection("Guided imports"),
            &command(),
        )
        .unwrap();
    let (owner_token, _) = state.store.issue_session(owner, "browser").unwrap();
    let (stranger_token, _) = state.store.issue_session(stranger, "browser").unwrap();
    let inbox_root = root.path().join("guided-inbox");
    std::fs::create_dir_all(inbox_root.join("Album One")).unwrap();
    std::fs::write(
        inbox_root.join("Album One/disc.cue"),
        b"FILE \"disc.bin\" BINARY\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n",
    )
    .unwrap();
    std::fs::write(inbox_root.join("Album One/disc.bin"), vec![0_u8; 2352 * 10]).unwrap();
    Arc::make_mut(&mut state.inboxes).insert("Music shelf".into(), inbox_root);
    let service = state.service.clone();
    let app = router(state);

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/ingests/plan")
                .header("authorization", format!("Bearer {owner_token}"))
                .header("origin", "https://collector.example")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&serde_json::json!({
                        "collection_id": collection.id,
                        "packages": [{
                            "source": {"kind":"inbox","label":"Music shelf","package_name":"../Album One"},
                            "files": []
                        }]
                    }))
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/ingests/plan")
                .header("authorization", format!("Bearer {owner_token}"))
                .header("origin", "https://collector.example")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&serde_json::json!({
                        "collection_id": collection.id,
                        "packages": [{
                            "source": {"kind":"inbox","label":"Music shelf","package_name":"Album One"},
                            "files": []
                        }]
                    }))
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let plan: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(plan["packages"][0]["files"].as_array().unwrap().len(), 2);
    assert_eq!(plan["packages"][0]["anchors"][0]["selected"], true);

    let start_body = serde_json::to_vec(&serde_json::json!({
        "plan": plan,
        "enrichment": "none"
    }))
    .unwrap();
    let start = |key: &'static str| {
        Request::builder()
            .method("POST")
            .uri("/api/v1/ingests")
            .header("authorization", format!("Bearer {owner_token}"))
            .header("origin", "https://collector.example")
            .header("idempotency-key", key)
            .header("content-type", "application/json")
            .body(Body::from(start_body.clone()))
            .unwrap()
    };
    let response = app
        .clone()
        .oneshot(start("guided-inbox-start"))
        .await
        .unwrap();
    let status = response.status();
    let response_body = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    assert_eq!(
        status,
        StatusCode::ACCEPTED,
        "{}",
        String::from_utf8_lossy(&response_body)
    );
    let accepted: serde_json::Value = serde_json::from_slice(&response_body).unwrap();
    let import_id = accepted["imports"][0]["import_id"].as_str().unwrap();
    let response = app
        .clone()
        .oneshot(start("guided-inbox-start"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let replayed: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(replayed["imports"][0]["import_id"], import_id);

    assert!(service.run_next_job("guided-http-staging").unwrap());
    assert!(service.run_next_job("guided-http-analysis").unwrap());
    use collector_app::JobLane;
    assert!(
        !service
            .run_next_job_in_lane("guided-http", JobLane::Publication)
            .unwrap()
    );
    assert!(
        service
            .run_next_job_in_lane("guided-http", JobLane::Background)
            .unwrap()
    );
    let publish = tokio::task::spawn_blocking(move || {
        service.run_next_job_in_lane("guided-http", JobLane::Publication)
    });
    let deadline = std::time::Duration::from_secs(3);
    tokio::time::timeout(deadline, projection_writing)
        .await
        .unwrap()
        .unwrap();

    let library_request = |filter| {
        Request::builder()
            .uri(format!(
                "/api/v1/library?collection_id={}&filter={filter}",
                collection.id
            ))
            .header("authorization", format!("Bearer {owner_token}"))
            .body(Body::empty())
            .unwrap()
    };
    let read_page = |request: Request<Body>| async {
        let response = tokio::time::timeout(deadline, app.clone().oneshot(request))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 128 * 1024)
            .await
            .unwrap();
        serde_json::from_slice::<serde_json::Value>(&body).unwrap()
    };
    let before = read_page(library_request("all")).await;
    assert_eq!(before["items"].as_array().unwrap().len(), 1);
    assert!(
        read_page(library_request("files_attached")).await["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    resume.send(()).unwrap();
    assert!(publish.await.unwrap().unwrap());
    let after = read_page(library_request("files_attached")).await;
    assert_eq!(after["items"][0]["id"], before["items"][0]["id"]);

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/ingests/{import_id}"))
                .header("authorization", format!("Bearer {owner_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let detail: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(detail["import"]["phase"], "published");

    let response = app
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/ingests/{import_id}"))
                .header("authorization", format!("Bearer {stranger_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn provisional_import_routes_converge_sources_and_hide_inbox_paths_and_other_users() {
    let (root, mut state) = state();
    state.exposure.public_curation = true;
    let owner = state
        .store
        .create_user("import-owner", "a long owner password", true)
        .unwrap();
    let stranger = state
        .store
        .create_user("import-stranger", "a long stranger password", true)
        .unwrap();
    let actor = Principal {
        user_id: owner,
        administrator: true,
        device_id: None,
    };
    let collection = state
        .service
        .create_collection(
            &test_authentication(&actor),
            typed_collection("Imports"),
            &command(),
        )
        .unwrap();
    let (owner_token, _) = state.store.issue_session(owner, "browser").unwrap();
    let (stranger_token, _) = state.store.issue_session(stranger, "browser").unwrap();
    let inbox_root = root.path().join("private-drop-root");
    std::fs::create_dir_all(inbox_root.join("package-one")).unwrap();
    std::fs::write(inbox_root.join("package-one/disc.bin"), b"data").unwrap();
    std::fs::write(inbox_root.join("loose.flac"), b"top-level original").unwrap();
    Arc::make_mut(&mut state.inboxes).insert("Optical shelf".into(), inbox_root.clone());
    let service = state.service.clone();
    let app = router(state);

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/collections/{}/inboxes", collection.id))
                .header("authorization", format!("Bearer {owner_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 8192)
        .await
        .unwrap();
    let text = String::from_utf8(body.to_vec()).unwrap();
    assert!(text.contains("Optical shelf"));
    assert!(text.contains("package-one"));
    assert!(text.contains("loose.flac"));
    assert!(!text.contains(inbox_root.to_str().unwrap()));

    for index in 0..105 {
        std::fs::create_dir(inbox_root.join(format!("disc-{index:03}"))).unwrap();
    }
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/collections/{}/inboxes?packages=false",
                    collection.id
                ))
                .header("authorization", format!("Bearer {owner_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body = axum::body::to_bytes(response.into_body(), 8192)
        .await
        .unwrap();
    let labels: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(labels[0]["packages"], serde_json::json!([]));
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/collections/{}/inboxes/Optical%20shelf/packages?search=disc-&limit=50",
                    collection.id
                ))
                .header("authorization", format!("Bearer {owner_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 8192)
        .await
        .unwrap();
    let first: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(first["items"].as_array().unwrap().len(), 50);
    assert_eq!(first["items"][0], "disc-000");
    let cursor = first["next_cursor"].as_str().unwrap();
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/collections/{}/inboxes/Optical%20shelf/packages?search=disc-&limit=50&cursor={cursor}", collection.id))
                .header("authorization", format!("Bearer {owner_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body = axum::body::to_bytes(response.into_body(), 8192)
        .await
        .unwrap();
    let second: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(second["items"][0], "disc-050");
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/collections/{}/inboxes/Optical%20shelf/packages?search=disc-104",
                    collection.id
                ))
                .header("authorization", format!("Bearer {stranger_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/imports")
                .header("authorization", format!("Bearer {owner_token}"))
                .header("origin", "https://collector.example")
                .header("idempotency-key", "create-browser-import")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&serde_json::json!({
                        "collection_id": collection.id,
                        "package_name": "browser-package",
                        "files": [{"name":"disc.bin","bytes":4,"sha256":null}]
                    }))
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 16 * 1024)
        .await
        .unwrap();
    let browser: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let import_id = browser["id"].as_str().unwrap();
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/imports/{import_id}/files/0?offset=0"))
                .header("authorization", format!("Bearer {owner_token}"))
                .header("origin", "https://collector.example")
                .header("content-type", "application/octet-stream")
                .body(Body::from("data"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 16 * 1024)
        .await
        .unwrap();
    let staged: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(staged["phase"], "analyzing");
    assert_eq!(staged["files"][0]["received_bytes"], 4);

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/imports/{import_id}/analysis"))
                .header("authorization", format!("Bearer {owner_token}"))
                .header("origin", "https://collector.example")
                .header("idempotency-key", "analyze-browser-import")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"module":"org.junk.music"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert!(service.run_next_job("http-analysis-worker").unwrap());
    let analyzed = service
        .provisional_import(&actor, import_id.parse().unwrap())
        .unwrap();
    assert_eq!(analyzed.phase, collector_app::ImportPhase::AwaitingReview);
    assert!(analyzed.candidates.is_empty());
    assert!(!analyzed.limitations.is_empty());
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/imports/{import_id}/review"))
                .header("authorization", format!("Bearer {owner_token}"))
                .header("origin", "https://collector.example")
                .header("idempotency-key", "review-browser-import")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&serde_json::json!({
                        "expected_revision": analyzed.revision,
                        "identity": {"identity":"unidentified"},
                        "association": {"item_id":null,"specimen_id":null,"component_id":null,"carrier_id":null},
                        "expected_item_revision": null
                    }))
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 16 * 1024)
        .await
        .unwrap();
    let reviewed: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(reviewed["review"]["identity"]["identity"], "unidentified");
    assert!(
        !String::from_utf8(body.to_vec())
            .unwrap()
            .contains("verified")
    );

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/imports/{import_id}/publish"))
                .header("authorization", format!("Bearer {owner_token}"))
                .header("origin", "https://collector.example")
                .header("idempotency-key", "publish-browser-import")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert!(service.run_next_job("http-publication-worker").unwrap());
    assert_eq!(
        service
            .provisional_import(&actor, import_id.parse().unwrap())
            .unwrap()
            .phase,
        collector_app::ImportPhase::Published
    );

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/imports/{import_id}"))
                .header("authorization", format!("Bearer {stranger_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    for (package, expected) in [
        ("package-one", b"data".as_slice()),
        ("loose.flac", b"top-level original".as_slice()),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!(
                        "/api/v1/collections/{}/inboxes/Optical%20shelf/stage",
                        collection.id
                    ))
                    .header("authorization", format!("Bearer {owner_token}"))
                    .header("origin", "https://collector.example")
                    .header("idempotency-key", format!("stage-inbox-{package}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({"package":package}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        let body = axum::body::to_bytes(response.into_body(), 16 * 1024)
            .await
            .unwrap();
        let inbox: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(
            !String::from_utf8(body.to_vec())
                .unwrap()
                .contains(inbox_root.to_str().unwrap())
        );
        assert!(service.run_next_job("http-import-worker").unwrap());
        let inbox_id: ImportId = inbox["import"]["id"].as_str().unwrap().parse().unwrap();
        let completed = service.provisional_import(&actor, inbox_id).unwrap();
        assert_eq!(completed.phase, collector_app::ImportPhase::Analyzing);
        assert_eq!(completed.files[0].digest, Some(Digest::sha256(expected)));
    }
}

#[tokio::test]
async fn legacy_upload_routes_delegate_to_imports_and_use_a_distinct_publication_job() {
    let (_root, mut state) = state();
    state.ingress = Ingress::Private;
    let user = state
        .store
        .create_user("legacy-upload-owner", "a long owner password", true)
        .unwrap();
    let actor = Principal {
        user_id: user,
        administrator: true,
        device_id: None,
    };
    let collection = state
        .service
        .create_collection(
            &test_authentication(&actor),
            typed_collection("Legacy uploads"),
            &command(),
        )
        .unwrap();
    let item = Item {
        purchase_orders: vec![],
        lifecycle: Default::default(),
        id: ItemId::new(),
        collection_id: collection.id,
        revision: Revision(0),
        title: "Compatibility adapter".into(),
        subtitle: String::new(),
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
        updated_at: chrono::Utc::now(),
    };
    let saved = state
        .service
        .save_item(&actor, item.id, item.into(), Revision(0), &command())
        .unwrap();
    let (token, _) = state.store.issue_session(user, "browser").unwrap();
    let service = state.service.clone();
    let app = router(state);

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/uploads")
                .header("authorization", format!("Bearer {token}"))
                .header("origin", "https://collector.example")
                .header("idempotency-key", "legacy-create")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&serde_json::json!({
                        "item_id": saved.id,
                        "expected_revision": saved.revision,
                        "files": [{"name":"disc.bin","bytes":4,"sha256":null}]
                    }))
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 16 * 1024)
        .await
        .unwrap();
    let upload: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let handle: JobId = upload["id"].as_str().unwrap().parse().unwrap();
    let import_id = ImportId(handle.0);
    assert_eq!(
        service.provisional_import(&actor, import_id).unwrap().phase,
        collector_app::ImportPhase::Staging
    );
    assert!(service.jobs(&actor).unwrap().is_empty());

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/uploads/{handle}/files/0?offset=0"))
                .header("authorization", format!("Bearer {token}"))
                .header("origin", "https://collector.example")
                .header("content-type", "application/octet-stream")
                .body(Body::from("data"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/uploads/{handle}/commit"))
                .header("authorization", format!("Bearer {token}"))
                .header("origin", "https://collector.example")
                .header("idempotency-key", "legacy-commit")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let body = axum::body::to_bytes(response.into_body(), 16 * 1024)
        .await
        .unwrap();
    let accepted: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let job: JobId = accepted["job_id"].as_str().unwrap().parse().unwrap();
    assert_ne!(job, handle);
    assert!(service.run_next_job("legacy-http-worker").unwrap());
    assert_eq!(service.job(&actor, job).unwrap().state, JobState::Completed);
    assert_eq!(
        service.provisional_import(&actor, import_id).unwrap().phase,
        collector_app::ImportPhase::Published
    );
    assert_eq!(
        service
            .item_presented(&actor, saved.id)
            .unwrap()
            .captures
            .len(),
        1
    );

    let response = app
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/uploads/{handle}"))
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 16 * 1024)
        .await
        .unwrap();
    let upload: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(upload["state"], "completed");
}

#[tokio::test]
async fn provisional_import_routes_follow_curation_listener_composition() {
    let import = ImportId::new();
    let collection = CollectionId::new();
    for enabled in [false, true] {
        let (_root, mut state) = state();
        state.exposure.public_curation = enabled;
        let app = router(state);
        for (method, path, body) in [
            (
                "POST",
                "/api/v1/imports".into(),
                serde_json::json!({"collection_id":collection,"package_name":"package","files":[{"name":"disc.bin","bytes":4,"sha256":null}]}),
            ),
            (
                "GET",
                format!("/api/v1/imports/{import}"),
                serde_json::Value::Null,
            ),
            (
                "POST",
                format!("/api/v1/imports/{import}/analysis"),
                serde_json::json!({"module":"org.junk.music"}),
            ),
            (
                "PUT",
                format!("/api/v1/imports/{import}/review"),
                serde_json::json!({"expected_revision":1,"identity":{"identity":"unidentified"},"association":{"item_id":null,"specimen_id":null,"component_id":null,"carrier_id":null},"expected_item_revision":null}),
            ),
            (
                "POST",
                format!("/api/v1/imports/{import}/publish"),
                serde_json::Value::Null,
            ),
            (
                "PUT",
                format!("/api/v1/imports/{import}/files/0?offset=0"),
                serde_json::Value::Null,
            ),
            (
                "GET",
                format!("/api/v1/collections/{collection}/inboxes"),
                serde_json::Value::Null,
            ),
            (
                "GET",
                format!("/api/v1/collections/{collection}/catalog-snapshots"),
                serde_json::Value::Null,
            ),
            (
                "GET",
                format!("/api/v1/captures/{collection}/operations?representation_id={collection}"),
                serde_json::Value::Null,
            ),
            (
                "POST",
                format!("/api/v1/collections/{collection}/inboxes/label/stage"),
                serde_json::json!({"package":"package"}),
            ),
            (
                "POST",
                format!("/api/v1/ingests/{import}/inbox-cleanup"),
                serde_json::json!({"source_is_idle":true}),
            ),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(&path)
                        .header("origin", "https://collector.example")
                        .header("idempotency-key", "import-listener-probe")
                        .header("content-type", "application/json")
                        .body(Body::from(if body.is_null() {
                            Vec::new()
                        } else {
                            serde_json::to_vec(&body).unwrap()
                        }))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                if enabled {
                    StatusCode::UNAUTHORIZED
                } else {
                    StatusCode::NOT_FOUND
                }
            );
        }
    }
}

#[tokio::test]
async fn catalog_administration_routes_follow_administration_listener_composition() {
    let collection = CollectionId::new();
    let snapshot = SnapshotId::new();
    for enabled in [false, true] {
        let (_root, mut state) = state();
        state.exposure.public_administration = enabled;
        let app = router(state);
        for (method, path, body) in [
            ("GET", "/api/v1/admin/catalog-sources".into(), None),
            ("GET", "/api/v1/admin/audio-connection".into(), None),
            (
                "PUT",
                "/api/v1/admin/audio-connection".into(),
                Some(serde_json::json!({"expected_revision":0,"remote_media_allowed":true})),
            ),
            (
                "GET",
                format!("/api/v1/admin/collections/{collection}/catalog-snapshots"),
                None,
            ),
            (
                "POST",
                format!("/api/v1/admin/collections/{collection}/catalog-snapshots"),
                Some(serde_json::json!({"source":"nes"})),
            ),
            (
                "PUT",
                format!(
                    "/api/v1/admin/collections/{collection}/catalog-snapshots/{snapshot}/active"
                ),
                Some(serde_json::json!({"snapshot_id":snapshot})),
            ),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(&path)
                        .header("origin", "https://collector.example")
                        .header("idempotency-key", "catalog-listener-probe")
                        .header("content-type", "application/json")
                        .body(Body::from(
                            body.map(|value| serde_json::to_vec(&value).unwrap())
                                .unwrap_or_default(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                if enabled {
                    StatusCode::UNAUTHORIZED
                } else {
                    StatusCode::NOT_FOUND
                },
                "{method} {path}, administration={enabled}"
            );
        }
    }
}

#[tokio::test]
async fn physical_lifecycle_routes_follow_curation_listener_composition() {
    let id = ItemId::new();
    let specimen = SpecimenId::new();
    let component = ComponentId::new();
    let loan = LoanId::new();
    let requests = [
        (
            "POST",
            format!("/api/v1/items/{id}/specimens"),
            serde_json::json!({"expected_revision":1,"details":{"label":"copy","condition":"good","ownership":"owned","possession":"present","acquisition":null,"private_notes":null}}),
        ),
        (
            "PUT",
            format!("/api/v1/items/{id}/specimens/{specimen}"),
            serde_json::json!({"expected_revision":1,"details":{"label":"copy","condition":"good","ownership":"owned","possession":"present","acquisition":null,"private_notes":null}}),
        ),
        (
            "POST",
            format!("/api/v1/items/{id}/specimens/{specimen}/components"),
            serde_json::json!({"expected_revision":1,"details":{"label":"disc","kind":"optical_disc","position":1,"carrier":{"label":"disc","kind":"optical_disc"}}}),
        ),
        (
            "PUT",
            format!("/api/v1/items/{id}/specimens/{specimen}/components/{component}"),
            serde_json::json!({"expected_revision":1,"details":{"label":"disc","kind":"optical_disc","position":1,"carrier":{"label":"disc","kind":"optical_disc"}}}),
        ),
        (
            "DELETE",
            format!(
                "/api/v1/items/{id}/specimens/{specimen}/components/{component}?expected_revision=1"
            ),
            serde_json::Value::Null,
        ),
        (
            "POST",
            format!("/api/v1/items/{id}/specimens/{specimen}/loans"),
            serde_json::json!({"expected_revision":1,"command":{"contact":"person","lent_at":"2026-09-10","due_at":null}}),
        ),
        (
            "POST",
            format!("/api/v1/items/{id}/specimens/{specimen}/loans/{loan}/return"),
            serde_json::json!({"expected_revision":1,"command":{"returned_at":"2026-09-11","possession":"present"}}),
        ),
        (
            "POST",
            format!("/api/v1/items/{id}/specimens/{specimen}/loans/{loan}/correct"),
            serde_json::json!({"expected_revision":1,"command":{"contact":"person","lent_at":"2026-09-10","due_at":null,"returned_at":null}}),
        ),
        (
            "POST",
            format!("/api/v1/items/{id}/specimens/{specimen}/dispose"),
            serde_json::json!({"expected_revision":1,"command":{"date":"2026-09-12","reason":"test","possession":"elsewhere"}}),
        ),
        (
            "POST",
            format!("/api/v1/items/{id}/specimens/{specimen}/dispose/undo"),
            serde_json::json!({"expected_revision":1}),
        ),
        (
            "DELETE",
            format!("/api/v1/items/{id}/specimens/{specimen}?expected_revision=1"),
            serde_json::Value::Null,
        ),
    ];
    for enabled in [false, true] {
        let (_root, mut state) = state();
        state.exposure.public_curation = enabled;
        let app = router(state);
        for (method, path, body) in &requests {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(*method)
                        .uri(path)
                        .header("origin", "https://collector.example")
                        .header("idempotency-key", "listener-composition-probe")
                        .header("content-type", "application/json")
                        .body(Body::from(if body.is_null() {
                            Vec::new()
                        } else {
                            serde_json::to_vec(body).unwrap()
                        }))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                if enabled {
                    StatusCode::UNAUTHORIZED
                } else {
                    StatusCode::NOT_FOUND
                },
                "{method} {path}, curation={enabled}"
            );
        }
    }
}

#[tokio::test]
async fn asset_mutations_follow_curation_listener_composition() {
    let collection = CollectionId::new();
    let asset = AssetId::new();
    let item = ItemId::new();
    let requests = [
        (
            "POST",
            format!(
                "/api/v1/collections/{collection}/assets?subject_kind=item&subject_id={item}&kind=cover&visibility=shared"
            ),
            b"image".to_vec(),
        ),
        (
            "PUT",
            format!("/api/v1/collections/{collection}/assets/{asset}/metadata"),
            serde_json::to_vec(&serde_json::json!({
                "expected_revision": 1,
                "command": {"visibility":"shared","alt_text":"cover"}
            }))
            .unwrap(),
        ),
        (
            "POST",
            format!("/api/v1/collections/{collection}/assets/{asset}/archive?expected_revision=1"),
            vec![],
        ),
    ];
    for enabled in [false, true] {
        let (_root, mut state) = state();
        state.exposure.public_curation = enabled;
        let app = router(state);
        for (method, path, body) in &requests {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(*method)
                        .uri(path)
                        .header("origin", "https://collector.example")
                        .header("idempotency-key", "asset-listener-probe")
                        .header("content-type", "application/json")
                        .body(Body::from(body.clone()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                if enabled {
                    StatusCode::UNAUTHORIZED
                } else {
                    StatusCode::NOT_FOUND
                },
                "{method} {path}, curation={enabled}"
            );
        }
    }
}
#[tokio::test]
async fn protected_upload_routes_reject_untrusted_callers_before_reading_bodies() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (_root, mut state) = state();
    state.ingress = Ingress::Private;
    let viewer = state
        .store
        .create_user("upload-viewer", "a long viewer password", false)
        .unwrap();
    let (token, _) = state.store.issue_session(viewer, "browser").unwrap();
    let app = router(state);
    for (path, credential, expected) in [
        ("/api/v1/intake-discoveries", None, StatusCode::UNAUTHORIZED),
        ("/api/v1/imports", None, StatusCode::UNAUTHORIZED),
        (
            "/api/v1/admin/collections",
            Some(token.as_str()),
            StatusCode::FORBIDDEN,
        ),
    ] {
        let polled = Arc::new(AtomicBool::new(false));
        let observed = polled.clone();
        let body = Body::from_stream(futures_util::stream::once(async move {
            observed.store(true, Ordering::SeqCst);
            Err::<axum::body::Bytes, _>(std::io::Error::other("untrusted body was read"))
        }));
        let mut request = Request::builder()
            .method("POST")
            .uri(path)
            .header("origin", "https://collector.example")
            .header("content-type", "application/json");
        if let Some(token) = credential {
            request = request.header("cookie", format!("collector_session={token}"));
        }
        let response = app
            .clone()
            .oneshot(request.body(body).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), expected, "{path}");
        assert!(
            !polled.load(Ordering::SeqCst),
            "{path} read a rejected caller's body"
        );
    }
}

#[tokio::test]
async fn private_surface_still_requires_authentication_and_csrf_origin() {
    let (_root, mut state) = state();
    state.ingress = Ingress::Private;
    let viewer = state
        .store
        .create_user("viewer", "a long viewer password", false)
        .unwrap();
    let (viewer_token, _) = state.store.issue_session(viewer, "browser").unwrap();
    let app = router(state);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/admin/settings")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let body = axum::body::to_bytes(response.into_body(), 8192)
        .await
        .unwrap();
    let error: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(error["error"]["code"], "unauthenticated");
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/admin/settings")
                .header("authorization", format!("Bearer {viewer_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = axum::body::to_bytes(response.into_body(), 8192)
        .await
        .unwrap();
    let error: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(error["error"]["code"], "forbidden");
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/login")
                .header("origin", "https://attacker.example")
                .header("content-type", "application/json")
                .body(Body::from(
                    "{\"username\":\"owner\",\"password\":\"secret\"}",
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = axum::body::to_bytes(response.into_body(), 8192)
        .await
        .unwrap();
    let error: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(error["error"]["code"], "origin_not_allowed");
}

#[tokio::test]
async fn browser_origin_attack_matrix() {
    let (_root, state) = state();
    let app = router(state);
    for origin in [
        None,
        Some("null"),
        Some("not-an-origin"),
        Some("https://collector.example/"),
        Some("https://sibling.collector.example"),
        Some("https://collector.example:444"),
        Some("http://collector.example"),
    ] {
        let mut request = Request::builder()
            .method("POST")
            .uri("/api/v1/auth/login")
            .header("content-type", "application/json");
        if let Some(origin) = origin {
            request = request.header("origin", origin);
        }
        let response = app
            .clone()
            .oneshot(
                request
                    .body(Body::from(
                        "{\"username\":\"owner\",\"password\":\"wrong password\"}",
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{origin:?}");
        let body = axum::body::to_bytes(response.into_body(), 8192)
            .await
            .unwrap();
        let error: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(error["error"]["code"], "origin_not_allowed");
    }

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/login")
                .header("origin", "https://collector.example")
                .header("content-type", "application/json")
                .body(Body::from(
                    "{\"username\":\"owner\",\"password\":\"wrong password\"}",
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn recovery_code_reminder_is_asked_once_and_never_shows_codes() {
    let (_root, state) = state();
    state
        .store
        .create_user("owner", "a sufficiently long password", true)
        .unwrap();
    let app = router(state);
    let login = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/login")
                .header("origin", "https://collector.example")
                .header("content-type", "application/json")
                .body(Body::from("{\"username\":\"owner\",\"password\":\"a sufficiently long password\",\"device_name\":\"Browser\"}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::OK);
    let cookie = login.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let send = |method: &str, uri: &str, cookie: Option<&str>| {
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .header("origin", "https://collector.example");
        if let Some(cookie) = cookie {
            request = request.header("cookie", cookie);
        }
        app.clone().oneshot(request.body(Body::empty()).unwrap())
    };
    let status = |response: axum::response::Response| async move {
        assert_eq!(response.status(), StatusCode::OK);
        serde_json::from_slice::<serde_json::Value>(
            &axum::body::to_bytes(response.into_body(), 8192)
                .await
                .unwrap(),
        )
        .unwrap()
    };

    // Signed out: neither the status nor the answer is available.
    let anonymous = send("GET", "/api/v1/security/recovery-codes", None)
        .await
        .unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    let anonymous = send("POST", "/api/v1/security/recovery-prompt/dismiss", None)
        .await
        .unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);

    let first = status(
        send("GET", "/api/v1/security/recovery-codes", Some(&cookie))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(
        first,
        serde_json::json!({"unused": 0, "made_at": null, "ever_made": false, "ask": true})
    );

    // "Not now" stops the asking, and saying it twice is harmless.
    for _ in 0..2 {
        let dismissed = send(
            "POST",
            "/api/v1/security/recovery-prompt/dismiss",
            Some(&cookie),
        )
        .await
        .unwrap();
        assert_eq!(dismissed.status(), StatusCode::NO_CONTENT);
    }
    let declined = status(
        send("GET", "/api/v1/security/recovery-codes", Some(&cookie))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(declined["ask"], false);
    assert_eq!(declined["ever_made"], false);

    let made = send("POST", "/api/v1/security/recovery-codes", Some(&cookie))
        .await
        .unwrap();
    assert_eq!(made.status(), StatusCode::OK);
    let codes: Vec<String> =
        serde_json::from_slice(&axum::body::to_bytes(made.into_body(), 8192).await.unwrap())
            .unwrap();
    let after = status(
        send("GET", "/api/v1/security/recovery-codes", Some(&cookie))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(after["ask"], false);
    assert_eq!(after["ever_made"], true);
    assert_eq!(after["unused"], codes.len());
    let shown = after.to_string();
    assert!(
        codes.iter().all(|code| !shown.contains(code.as_str())),
        "the status repeated a recovery code"
    );
}

#[tokio::test]
async fn browser_approved_enrollment_issues_and_revokes_native_credential() {
    let (_root, state) = state();
    state
        .store
        .create_user("owner", "a sufficiently long password", true)
        .unwrap();
    let app = router(state);
    let login = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/login")
                .header("origin", "https://collector.example")
                .header("x-collector-client", "native")
                .header("content-type", "application/json")
                .body(Body::from("{\"username\":\"owner\",\"password\":\"a sufficiently long password\",\"device_name\":\"Browser\"}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::OK);
    let cookie = login.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let login_body = axum::body::to_bytes(login.into_body(), 8192).await.unwrap();
    assert!(serde_json::from_slice::<serde_json::Value>(&login_body).unwrap()["token"].is_null());

    let started = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/enrollments/start")
                .header("content-type", "application/json")
                .body(Body::from("{\"device_name\":\"Native test\"}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(started.status(), StatusCode::OK);
    let started: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(started.into_body(), 8192)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(started["verification_url"], "/pair");

    let approved = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/enrollments/approve")
                .header("origin", "https://collector.example")
                .header("cookie", &cookie)
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({"user_code": started["user_code"]}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(approved.status(), StatusCode::OK);

    let completed = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/v1/enrollments/{}/complete",
                    started["id"].as_str().unwrap()
                ))
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({"completion_secret": started["completion_secret"]})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(completed.status(), StatusCode::OK);
    let completed: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(completed.into_body(), 16384)
            .await
            .unwrap(),
    )
    .unwrap();
    let credential = completed["credential"].as_str().unwrap();

    let accepted = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/collection-search")
                .header("authorization", format!("Bearer {credential}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(accepted.status(), StatusCode::OK);

    let revoked = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!(
                    "/api/v1/security/native-devices/{}?expected_revision=1",
                    completed["device_id"].as_str().unwrap()
                ))
                .header("origin", "https://collector.example")
                .header("cookie", &cookie)
                .header("idempotency-key", "revoke-native-test")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(revoked.status(), StatusCode::NO_CONTENT);
    let rejected = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/collection-search")
                .header("authorization", format!("Bearer {credential}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rejected.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn native_credential_renew_endpoint_rotates_and_rejects_invalid_callers() {
    let (_root, state) = state();
    let owner = state
        .store
        .create_user("owner", "a sufficiently long password", true)
        .unwrap();
    let (session_token, _) = state.store.issue_session(owner, "owner browser").unwrap();
    let cookie = format!("collector_session={session_token}");
    let app = router(state.clone());

    let start = state
        .store
        .start_enrollment(Some(owner), "Trash Amp Desktop", "/pair")
        .unwrap();
    state
        .store
        .approve_enrollment(owner, &start.user_code)
        .unwrap();
    let issued = state
        .store
        .complete_enrollment(start.id, &start.completion_secret)
        .unwrap();

    // Browser cookie session cannot call native renewal.
    let browser_denied = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/security/native-devices/current/renew")
                .header("origin", "https://collector.example")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(browser_denied.status(), StatusCode::FORBIDDEN);

    // Native bearer token renews without an Origin header.
    let renewed_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/security/native-devices/current/renew")
                .header("authorization", format!("Bearer {}", issued.credential))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(renewed_response.status(), StatusCode::OK);
    let renewed_body = axum::body::to_bytes(renewed_response.into_body(), 8192)
        .await
        .unwrap();
    let renewed: serde_json::Value = serde_json::from_slice(&renewed_body).unwrap();
    assert_eq!(renewed["device_id"], issued.device_id.to_string());
    let new_token = renewed["credential"].as_str().unwrap().to_owned();
    assert_ne!(new_token, issued.credential);

    // Both the rotated token and the grace-window token work immediately after rotation.
    for token in [&new_token, &issued.credential] {
        let ok = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/me")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
    }

    // Revoking with expected_revision=1 still succeeds (renewal does not bump revision).
    let revoked = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!(
                    "/api/v1/security/native-devices/{}?expected_revision=1",
                    issued.device_id
                ))
                .header("origin", "https://collector.example")
                .header("cookie", &cookie)
                .header("idempotency-key", "revoke-renewed-native")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(revoked.status(), StatusCode::NO_CONTENT);

    // Calling renew with a revoked bearer token (and no Origin) returns 401 revoked_credential,
    // not 403 origin_not_allowed.
    let revoked_renew = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/security/native-devices/current/renew")
                .header("authorization", format!("Bearer {new_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(revoked_renew.status(), StatusCode::UNAUTHORIZED);
    let body = axum::body::to_bytes(revoked_renew.into_body(), 8192)
        .await
        .unwrap();
    let error: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(error["error"]["code"], "revoked_credential");
}

#[tokio::test]
async fn direct_grant_api_matches_owner_policy_and_removal_is_immediate() {
    let (_root, mut state) = state();
    state.exposure.public_curation = true;
    let owner = state
        .store
        .create_user("owner", "a sufficiently long password", true)
        .unwrap();
    let member = state
        .store
        .create_user("member", "another sufficiently long password", false)
        .unwrap();
    let administrator = state
        .store
        .create_user("administrator", "administrator long password", true)
        .unwrap();
    let (owner_token, owner_auth) = state.store.issue_session(owner, "owner browser").unwrap();
    let (member_token, _) = state.store.issue_session(member, "member browser").unwrap();
    let (administrator_token, _) = state
        .store
        .issue_session(administrator, "administrator browser")
        .unwrap();
    let collection = state
        .service
        .create_collection(&owner_auth, typed_collection("Access policy"), &command())
        .unwrap();
    let app = router(state);

    let added = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!(
                    "/api/v1/collections/{}/grants/member",
                    collection.id
                ))
                .header("origin", "https://collector.example")
                .header("authorization", format!("Bearer {owner_token}"))
                .header("idempotency-key", "add-member")
                .header("content-type", "application/json")
                .body(Body::from("{\"expected_revision\":0,\"role\":\"viewer\"}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(added.status(), StatusCode::OK);

    // A viewer is told they lack the role; an administrator with no grant
    // gets the same answer as for a collection that doesn't exist.
    for (token, refused) in [
        (&member_token, StatusCode::FORBIDDEN),
        (&administrator_token, StatusCode::NOT_FOUND),
    ] {
        let denied = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/collections/{}/grants", collection.id))
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(denied.status(), refused);
        let exact_denied = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/v1/collections/{}/grants/member",
                        collection.id
                    ))
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(exact_denied.status(), refused);
    }

    let removed = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!(
                    "/api/v1/collections/{}/grants/member?expected_revision=1",
                    collection.id
                ))
                .header("origin", "https://collector.example")
                .header("authorization", format!("Bearer {owner_token}"))
                .header("idempotency-key", "remove-member")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(removed.status(), StatusCode::NO_CONTENT);
    let no_access = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/items?collection_id={}", collection.id))
                .header("authorization", format!("Bearer {member_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_access.status(), StatusCode::NOT_FOUND);

    let last_owner = app
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!(
                    "/api/v1/collections/{}/grants/owner?expected_revision=1",
                    collection.id
                ))
                .header("origin", "https://collector.example")
                .header("authorization", format!("Bearer {owner_token}"))
                .header("idempotency-key", "remove-last-owner")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(last_owner.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn people_changes_are_written_to_the_security_audit_log() {
    let (root, mut state) = state();
    state.exposure.public_curation = true;
    let owner = state
        .store
        .create_user("owner", "a sufficiently long password", true)
        .unwrap();
    let member = state
        .store
        .create_user("member", "another sufficiently long password", false)
        .unwrap();
    let (owner_token, owner_auth) = state.store.issue_session(owner, "owner browser").unwrap();
    let (member_token, _) = state.store.issue_session(member, "member browser").unwrap();
    let collection = state
        .service
        .create_collection(&owner_auth, typed_collection("Audited"), &command())
        .unwrap();
    let app = router(state);
    let send = |method: &'static str, token: &str, uri: String, key: &str, body: Option<&str>| {
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .header("origin", "https://collector.example")
            .header("authorization", format!("Bearer {token}"))
            .header("idempotency-key", key);
        if body.is_some() {
            request = request.header("content-type", "application/json");
        }
        app.clone().oneshot(
            request
                .body(body.map_or_else(Body::empty, |body| Body::from(body.to_owned())))
                .unwrap(),
        )
    };
    let grant = |username: &str| format!("/api/v1/collections/{}/grants/{username}", collection.id);
    let audit = || {
        let private = rusqlite::Connection::open(root.path().join("state/private.sqlite")).unwrap();
        let mut statement = private
            .prepare("SELECT user_id,metadata FROM security_audit WHERE event='collection_access_changed' ORDER BY created_at,rowid")
            .unwrap();
        statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .unwrap()
            .map(|row| {
                let (user, metadata) = row.unwrap();
                let metadata: serde_json::Value = serde_json::from_str(&metadata).unwrap();
                (
                    user,
                    metadata["by"].clone(),
                    metadata["collection_id"].clone(),
                    metadata["old_role"].clone(),
                    metadata["new_role"].clone(),
                )
            })
            .collect::<Vec<_>>()
    };
    let entry = |old: serde_json::Value, new: serde_json::Value| {
        (
            member.to_string(),
            serde_json::json!(owner.to_string()),
            serde_json::json!(collection.id.to_string()),
            old,
            new,
        )
    };
    let viewer = r#"{"expected_revision":0,"role":"viewer"}"#;

    // Give access, and retry the same command: one entry.
    for _ in 0..2 {
        let added = send("PUT", &owner_token, grant("member"), "add", Some(viewer))
            .await
            .unwrap();
        assert_eq!(added.status(), StatusCode::OK);
    }
    assert_eq!(
        audit(),
        [entry(serde_json::Value::Null, serde_json::json!("viewer"))]
    );

    // Refused: a stale revision, someone who isn't an Owner, the only Owner.
    let stale = send("PUT", &owner_token, grant("member"), "stale", Some(viewer))
        .await
        .unwrap();
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    let not_owner = send(
        "PUT",
        &member_token,
        grant("member"),
        "self",
        Some(r#"{"expected_revision":1,"role":"owner"}"#),
    )
    .await
    .unwrap();
    assert_role_refused(not_owner.status());
    let last_owner = send(
        "DELETE",
        &owner_token,
        format!("{}?expected_revision=1", grant("owner")),
        "last-owner",
        None,
    )
    .await
    .unwrap();
    assert_eq!(last_owner.status(), StatusCode::CONFLICT);
    assert_eq!(audit().len(), 1);

    let changed = send(
        "PUT",
        &owner_token,
        grant("member"),
        "curator",
        Some(r#"{"expected_revision":1,"role":"curator"}"#),
    )
    .await
    .unwrap();
    assert_eq!(changed.status(), StatusCode::OK);
    let removed = send(
        "DELETE",
        &owner_token,
        format!("{}?expected_revision=2", grant("member")),
        "remove",
        None,
    )
    .await
    .unwrap();
    assert_eq!(removed.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        audit(),
        [
            entry(serde_json::Value::Null, serde_json::json!("viewer")),
            entry(serde_json::json!("viewer"), serde_json::json!("curator")),
            entry(serde_json::json!("curator"), serde_json::Value::Null),
        ]
    );
}

#[tokio::test]
async fn administrators_see_and_change_one_account_s_access_across_collections() {
    let (_root, mut state) = state();
    state.exposure.public_administration = true;
    let owner = state
        .store
        .create_user("owner", "a sufficiently long password", true)
        .unwrap();
    let member = state
        .store
        .create_user("member", "another sufficiently long password", false)
        .unwrap();
    let administrator = state
        .store
        .create_user("administrator", "administrator long password", true)
        .unwrap();
    let (owner_token, owner_auth) = state.store.issue_session(owner, "owner browser").unwrap();
    let (member_token, _) = state.store.issue_session(member, "member browser").unwrap();
    let (administrator_token, _) = state
        .store
        .issue_session(administrator, "administrator browser")
        .unwrap();
    let collection = state
        .service
        .create_collection(&owner_auth, typed_collection("Shared music"), &command())
        .unwrap();
    state
        .service
        .grant(&owner_auth, collection.id, member, Role::Viewer, &command())
        .unwrap();
    let app = router(state);
    let send = |method: &str, user: UserId, token: &str, key: &str, body: Option<String>| {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("/api/v1/admin/users/{user}/access"))
            .header("origin", "https://collector.example")
            .header("authorization", format!("Bearer {token}"))
            .header("idempotency-key", key);
        if body.is_some() {
            request = request.header("content-type", "application/json");
        }
        let request = request
            .body(body.map_or_else(Body::empty, Body::from))
            .unwrap();
        let app = app.clone();
        async move {
            let response = app.oneshot(request).await.unwrap();
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
                .await
                .unwrap();
            (
                status,
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap_or_default(),
            )
        }
    };

    // Not an administrator: refused, even for their own access.
    let (status, _) = send("GET", member, &member_token, "-", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let change = |revision: u64, role: &str| {
        Some(format!(
            "{{\"changes\":[{{\"collection_id\":\"{}\",\"expected_revision\":{revision},\"role\":{role}}}]}}",
            collection.id
        ))
    };
    let (status, _) = send("PUT", member, &member_token, "m", change(1, "null")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // An administrator with no role in the collection sees the grants.
    let (status, owner_view) = send("GET", owner, &administrator_token, "-", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(owner_view["collections"][0]["role"], "owner");
    assert_eq!(owner_view["collections"][0]["only_owner"], true);
    let (status, member_view) = send("GET", member, &administrator_token, "-", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(member_view["account"]["username"], "member");
    assert_eq!(member_view["collections"][0]["name"], "Shared music");
    assert_eq!(member_view["collections"][0]["role"], "viewer");
    let revision = member_view["collections"][0]["revision"].as_u64().unwrap();

    // The only Owner can't be removed, with the People page's error.
    let (status, refused) = send(
        "PUT",
        owner,
        &administrator_token,
        "remove-owner",
        change(
            owner_view["collections"][0]["revision"].as_u64().unwrap(),
            "null",
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(refused["error"]["code"], "last_owner");

    let (status, changed) = send(
        "PUT",
        member,
        &administrator_token,
        "raise-member",
        change(revision, "\"curator\""),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(changed["collections"][0]["role"], "curator");
    // Still no entries for the administrator: the view shows grants only.
    let entries = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/items?collection_id={}", collection.id))
                .header("authorization", format!("Bearer {administrator_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(entries.status(), StatusCode::NOT_FOUND);

    // People: an Owner naming an account that doesn't exist is told so,
    // not signed out. Someone who can't manage access learns nothing.
    for (token, expected, code) in [
        (&owner_token, StatusCode::NOT_FOUND, "unknown_account"),
        (&member_token, StatusCode::FORBIDDEN, "forbidden"),
    ] {
        for method in ["GET", "PUT"] {
            let mut request = Request::builder()
                .method(method)
                .uri(format!(
                    "/api/v1/collections/{}/grants/nobody-by-this-name",
                    collection.id
                ))
                .header("origin", "https://collector.example")
                .header("authorization", format!("Bearer {token}"))
                .header("idempotency-key", format!("unknown-{method}-{code}"));
            let body = if method == "PUT" {
                request = request.header("content-type", "application/json");
                Body::from("{\"expected_revision\":0,\"role\":\"viewer\"}")
            } else {
                Body::empty()
            };
            let response = app
                .clone()
                .oneshot(request.body(body).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), expected, "{method} as {code}");
            let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
                .await
                .unwrap();
            let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body["error"]["code"], code);
        }
    }
}

#[tokio::test]
async fn account_revisions_and_last_admin_default_guards_surface_stable_errors() {
    let (_root, mut state) = state();
    state.exposure.public_administration = true;
    let administrator = state
        .store
        .create_user("owner", "a sufficiently long password", true)
        .unwrap();
    let member = state
        .store
        .create_user("member", "another sufficiently long password", false)
        .unwrap();
    let (token, _) = state
        .store
        .issue_session(administrator, "administrator browser")
        .unwrap();
    let app = router(state);
    let update = |expected_revision: u64, key: &str| {
        Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/admin/users/{member}"))
            .header("origin", "https://collector.example")
            .header("authorization", format!("Bearer {token}"))
            .header("idempotency-key", key)
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::json!({"expected_revision":expected_revision,"display_name":"Member profile","enabled":true,"administrator":false}).to_string(),
            ))
            .unwrap()
    };
    assert_eq!(
        app.clone()
            .oneshot(update(1, "member-update-first"))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        app.clone()
            .oneshot(update(1, "member-update-stale"))
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );

    let demote_last = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/admin/users/{administrator}"))
                .header("origin", "https://collector.example")
                .header("authorization", format!("Bearer {token}"))
                .header("idempotency-key", "demote-last-administrator")
                .header("content-type", "application/json")
                .body(Body::from("{\"expected_revision\":1,\"display_name\":\"Owner\",\"enabled\":true,\"administrator\":false}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(demote_last.status(), StatusCode::CONFLICT);
    let body = axum::body::to_bytes(demote_last.into_body(), 8192)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap()["error"]["code"],
        "last_administrator"
    );

    let disable_default = app
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/admin/users/{administrator}"))
                .header("origin", "https://collector.example")
                .header("authorization", format!("Bearer {token}"))
                .header("idempotency-key", "disable-default-account")
                .header("content-type", "application/json")
                .body(Body::from("{\"expected_revision\":1,\"display_name\":\"Owner\",\"enabled\":false,\"administrator\":true}"))
                .unwrap(),
        )
        .await
        .unwrap();
    let body = axum::body::to_bytes(disable_default.into_body(), 8192)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap()["error"]["code"],
        "default_reassignment_required"
    );
}

#[tokio::test]
async fn administrators_reset_other_passwords_and_sign_them_out_but_not_their_own() {
    let (_root, mut state) = state();
    state.exposure.public_administration = true;
    let administrator = state
        .store
        .create_user("owner", "a sufficiently long password", true)
        .unwrap();
    let member = state
        .store
        .create_user("member", "the member's old password", false)
        .unwrap();
    let (token, _) = state
        .store
        .issue_session(administrator, "administrator browser")
        .unwrap();
    let (member_token, _) = state.store.issue_session(member, "member browser").unwrap();
    let store = state.store.clone();
    let app = router(state);
    let reset = |user: UserId, body: serde_json::Value, key: &str, bearer: &str| {
        Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/admin/users/{user}/password"))
            .header("origin", "https://collector.example")
            .header("authorization", format!("Bearer {bearer}"))
            .header("idempotency-key", key)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let error_code = |response: axum::response::Response| async move {
        let body = axum::body::to_bytes(response.into_body(), 8192)
            .await
            .unwrap();
        serde_json::from_slice::<serde_json::Value>(&body).unwrap()["error"]["code"].clone()
    };

    // A member cannot reset anyone's password.
    let refused = app
        .clone()
        .oneshot(reset(
            administrator,
            serde_json::json!({"expected_revision":1,"password":"a takeover password"}),
            "member-resets-owner",
            &member_token,
        ))
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);

    // Too short, a stale revision and your own account are all refused and
    // change nothing.
    let short = app
        .clone()
        .oneshot(reset(
            member,
            serde_json::json!({"expected_revision":1,"password":"short"}),
            "reset-short",
            &token,
        ))
        .await
        .unwrap();
    assert_eq!(short.status(), StatusCode::BAD_REQUEST);
    let stale = app
        .clone()
        .oneshot(reset(
            member,
            serde_json::json!({"expected_revision":7,"password":"the member's new password"}),
            "reset-stale",
            &token,
        ))
        .await
        .unwrap();
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    let own = app
        .clone()
        .oneshot(reset(
            administrator,
            serde_json::json!({"expected_revision":1,"password":"the owner's new password"}),
            "reset-own",
            &token,
        ))
        .await
        .unwrap();
    assert_eq!(own.status(), StatusCode::BAD_REQUEST);
    assert!(
        store
            .login("owner", "a sufficiently long password", "check")
            .is_ok()
    );
    assert!(store.authenticate(&member_token).is_ok());

    let done = app
        .clone()
        .oneshot(reset(
            member,
            serde_json::json!({"expected_revision":1,"password":"the member's new password"}),
            "reset-member",
            &token,
        ))
        .await
        .unwrap();
    assert_eq!(done.status(), StatusCode::OK);
    let body = axum::body::to_bytes(done.into_body(), 8192).await.unwrap();
    let account: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(account["revision"], 2);
    assert_eq!(account["enabled"], true);
    // The member is signed out everywhere and only the new password works.
    assert!(store.authenticate(&member_token).is_err());
    assert!(
        store
            .login("member", "the member's old password", "check")
            .is_err()
    );
    assert!(
        store
            .login("member", "the member's new password", "check")
            .is_ok()
    );
    // The administrator's own session is untouched.
    assert!(store.authenticate(&token).is_ok());

    // Sending the same request again replays the answer without changing
    // the password a second time.
    let replay = app
        .clone()
        .oneshot(reset(
            member,
            serde_json::json!({"expected_revision":1,"password":"the member's new password"}),
            "reset-member",
            &token,
        ))
        .await
        .unwrap();
    assert_eq!(replay.status(), StatusCode::OK);
    let reused = app
        .clone()
        .oneshot(reset(
            member,
            serde_json::json!({"expected_revision":1,"password":"a different new password"}),
            "reset-member",
            &token,
        ))
        .await
        .unwrap();
    assert_eq!(reused.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(reused).await, "idempotency_conflict");
    assert!(
        store
            .login("member", "the member's new password", "check")
            .is_ok()
    );

    // Settings report how many enabled administrators there are, so the
    // page can say the last one cannot be disabled or demoted.
    let settings = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/admin/settings")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(settings.status(), StatusCode::OK);
    let body = axum::body::to_bytes(settings.into_body(), 65536)
        .await
        .unwrap();
    let settings: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(settings["enabled_administrators"], 1);
    assert!(settings["file"].is_object());
}

#[test]
fn range_boundaries() {
    assert_eq!(parse_range("bytes=0-0", 10), Some((0, 0)));
    assert_eq!(parse_range("bytes=5-", 10), Some((5, 9)));
    assert_eq!(parse_range("bytes=-3", 10), Some((7, 9)));
    assert_eq!(parse_range("bytes=0-99", 10), Some((0, 9)));
    assert_eq!(parse_range("bytes=10-", 10), None);
    assert_eq!(parse_range("bytes=0-0,2-2", 10), None);
    assert_eq!(parse_range("bytes=-0", 10), None);
    assert_eq!(parse_range("bytes=0-0", 0), None);
}

/// A music entry with one published cue/bin capture, owned by `owner` and
/// viewable by `viewer`, plus an entry in a second collection.
struct PublishedDisc {
    root: tempfile::TempDir,
    state: AppState,
    store: Arc<Store>,
    owner: UserId,
    viewer: UserId,
    actor: Principal,
    collection: Collection,
    item: Item,
    other_item_id: ItemId,
    pcm: Vec<u8>,
    published: collector_app::ImportView,
}

fn published_disc() -> PublishedDisc {
    let (root, mut state) = state();
    state.exposure.public_curation = true;
    let store = state.store.clone();
    let owner = store
        .create_user("derivative-owner", "a long derivative owner password", true)
        .unwrap();
    let viewer = store
        .create_user(
            "derivative-viewer",
            "a long derivative viewer password",
            false,
        )
        .unwrap();
    let actor = Principal {
        user_id: owner,
        administrator: true,
        device_id: None,
    };
    let collection = state
        .service
        .create_collection(
            &test_authentication(&actor),
            typed_collection("HTTP derivatives"),
            &command(),
        )
        .unwrap();
    collector_app::AccessPort::set_grant(
        store.as_ref(),
        UserId::new(),
        collection.id,
        viewer,
        Revision(0),
        Some(Role::Viewer),
    )
    .unwrap();
    let item = Item {
        purchase_orders: vec![],
        lifecycle: Default::default(),
        id: ItemId::new(),
        collection_id: collection.id,
        revision: Revision(0),
        title: "HTTP derivative disc".into(),
        subtitle: "Range fixture".into(),
        domain: ModuleData {
            module: ModuleId("org.junk.music".into()),
            schema_version: 1,
            payload: RawJson::from_value(serde_json::json!({
                "tracks":[{"position":1,"title":"","start":0,"length":2352}]
            })),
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
        updated_at: chrono::Utc::now(),
    };
    let item = state
        .service
        .save_item(&actor, item.id, item.into(), Revision(0), &command())
        .unwrap();
    let other_collection = state
        .service
        .create_collection(
            &test_authentication(&actor),
            typed_collection("Other HTTP collection"),
            &command(),
        )
        .unwrap();
    let other_item_id = ItemId::new();
    state
        .service
        .save_item(
            &actor,
            other_item_id,
            Item {
                purchase_orders: vec![],
                lifecycle: Default::default(),
                id: other_item_id,
                collection_id: other_collection.id,
                revision: Revision(0),
                title: "Other collection item".into(),
                subtitle: String::new(),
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
                updated_at: chrono::Utc::now(),
            }
            .into(),
            Revision(0),
            &command(),
        )
        .unwrap();
    let cue = b"FILE \"disc.bin\" BINARY\n TRACK 01 AUDIO\n INDEX 01 00:00:00\n";
    let pcm = (0..4 * 588)
        .flat_map(|frame| {
            let left = (frame as i16).wrapping_mul(17).to_le_bytes();
            let right = (frame as i16).wrapping_mul(-13).to_le_bytes();
            [left[0], left[1], right[0], right[1]]
        })
        .collect::<Vec<_>>();
    let created = state
        .service
        .create_provisional_import(
            &actor,
            collector_app::CreateImportCommand {
                collection_id: collection.id,
                source: collector_app::ImportSourceSummary {
                    kind: collector_app::ImportSourceKind::Browser,
                    label: None,
                    package_name: "http-derivative".into(),
                },
                files: vec![
                    collector_app::UploadFile {
                        visibility: Default::default(),
                        name: "disc.cue".into(),
                        bytes: ByteLength(cue.len() as u64),
                        sha256: None,
                    },
                    collector_app::UploadFile {
                        visibility: Default::default(),
                        name: "disc.bin".into(),
                        bytes: ByteLength(pcm.len() as u64),
                        sha256: None,
                    },
                ],
                association: CaptureAssociation {
                    item_id: Some(item.id),
                    ..Default::default()
                },
                expected_item_revision: Some(item.revision),
            },
            &command(),
        )
        .unwrap();
    state
        .service
        .stage_provisional_import_chunk(&actor, created.id, 0, 0, cue)
        .unwrap();
    state
        .service
        .stage_provisional_import_chunk(&actor, created.id, 1, 0, &pcm)
        .unwrap();
    state
        .service
        .enqueue_import_analysis(
            &actor,
            created.id,
            ModuleId("org.junk.music".into()),
            &command(),
        )
        .unwrap();
    state
        .service
        .run_next_job("http-derivative-analysis")
        .unwrap();
    let analyzed = state
        .service
        .provisional_import(&actor, created.id)
        .unwrap();
    let reviewed = state
        .service
        .review_provisional_import(
            &actor,
            created.id,
            collector_app::ReviewImportCommand {
                expected_revision: analyzed.revision,
                identity: collector_app::ImportIdentityDecision::Unidentified,
                association: CaptureAssociation {
                    item_id: Some(item.id),
                    ..Default::default()
                },
                expected_item_revision: Some(item.revision),
            },
            &command(),
        )
        .unwrap();
    state
        .service
        .enqueue_import_publication(&actor, reviewed.id, &command())
        .unwrap();
    state
        .service
        .run_next_job("http-derivative-publication")
        .unwrap();
    let published = state
        .service
        .provisional_import(&actor, created.id)
        .unwrap();
    PublishedDisc {
        root,
        state,
        store,
        owner,
        viewer,
        actor,
        collection,
        item,
        other_item_id,
        pcm,
        published,
    }
}

/// A viewer plays an entry's stored media and live stream but can't prepare
/// extra formats. Once their role is removed, the same requests answer exactly
/// as for an entry that doesn't exist. Needs no encoder: the original stream
/// is served as WAV.
#[tokio::test]
async fn viewer_media_follows_the_role_and_revocation_answers_as_missing() {
    let PublishedDisc {
        root: _root,
        mut state,
        store,
        viewer,
        collection,
        item,
        published,
        ..
    } = published_disc();
    // A stand-in flac that only answers `--version`, so a curator's request
    // to prepare is admitted without a real encoder. The job never runs.
    #[cfg(unix)]
    {
        let stand_in = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../collector-providers/tests/fixtures/failing-flac.sh");
        let tool = collector_providers::ConfiguredEncoder::probe(
            collector_providers::EncoderKind::Flac,
            stand_in,
        )
        .unwrap();
        state.service = state.service.clone().with_audio_converter(Arc::new(
            collector_providers::ProcessAudioConverter::new(Some(tool), None).unwrap(),
        ));
    }
    let curator = store
        .create_user("media-curator", "a long media curator password", false)
        .unwrap();
    collector_app::AccessPort::set_grant(
        store.as_ref(),
        UserId::new(),
        collection.id,
        curator,
        Revision(0),
        Some(Role::Curator),
    )
    .unwrap();
    let (viewer_token, _) = store.issue_session(viewer, "viewer browser").unwrap();
    let (curator_token, _) = store.issue_session(curator, "curator browser").unwrap();
    let app = router(state);
    let get = |path: String| {
        let app = app.clone();
        let token = viewer_token.clone();
        async move {
            let response = app
                .oneshot(
                    Request::builder()
                        .uri(path)
                        .header("authorization", format!("Bearer {token}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let body = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            (status, body)
        }
    };
    let representation = published.representation_id;
    let media = |item: ItemId| format!("/api/v1/items/{item}/representations/{representation}/0");
    let live = |item: ItemId| {
        format!("/api/v1/items/{item}/music-stream/{representation}?track=1&mode=original")
    };

    assert_eq!(get(media(item.id)).await.0, StatusCode::OK);
    assert_eq!(get(live(item.id)).await.0, StatusCode::OK);
    let prepare = |token: String, key: &'static str| {
        app.clone().oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/v1/items/{}/captures/{}/music-tracks/1/prepare",
                    item.id, published.capture_id
                ))
                .header("origin", "https://collector.example")
                .header("authorization", format!("Bearer {token}"))
                .header("idempotency-key", key)
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "source_representation_id": representation,
                        "profile": {"codec": "flac"}
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
    };
    let refused = prepare(viewer_token.clone(), "viewer-cannot-prepare")
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    // The same request from a curator gets past the role check, so the
    // refusal above is about the role and nothing else.
    let admitted = prepare(curator_token, "curator-can-prepare").await.unwrap();
    if cfg!(unix) {
        assert_eq!(admitted.status(), StatusCode::ACCEPTED);
    } else {
        assert_ne!(admitted.status(), StatusCode::FORBIDDEN);
    }

    collector_app::AccessPort::set_grant(
        store.as_ref(),
        UserId::new(),
        collection.id,
        viewer,
        Revision(1),
        None,
    )
    .unwrap();
    let missing = ItemId::new();
    for path in [&media as &dyn Fn(ItemId) -> String, &live] {
        let revoked = get(path(item.id)).await;
        assert_eq!(revoked.0, StatusCode::NOT_FOUND);
        assert_eq!(revoked, get(path(missing)).await);
    }
}

/// Music playback over HTTP that needs no encoder: the live stream's
/// refusals, the original stream as WAV with ranges, a live encoder that
/// stalls, what a viewer sees before anything is prepared, byte ranges on a
/// stored file, and that one entry's media can't be reached through another
/// entry's address.
#[tokio::test]
async fn music_media_http_original_stream_ranges_and_cross_collection() {
    let PublishedDisc {
        root,
        state,
        store,
        owner,
        viewer,
        item,
        other_item_id,
        pcm,
        published,
        ..
    } = published_disc();
    let (owner_token, _) = store.issue_session(owner, "owner browser").unwrap();
    let (viewer_token, _) = store.issue_session(viewer, "viewer browser").unwrap();
    let mut separate = state.clone();
    separate.remote_media_allowed = false;
    separate.direct_media = false;
    let separate = router(separate);
    // The stalled encoder writes a complete FLAC header with an unknown
    // length, as FFmpeg does when writing to a pipe, and then stops.
    #[cfg(unix)]
    let stalled = {
        use std::os::unix::fs::PermissionsExt;
        let tool = root.path().join("stalled-encoder");
        std::fs::write(
            &tool,
            r#"#!/bin/sh
/bin/sleep 60 &
printf '%s %s\n' "$$" "$!" > "$0.pid"
printf 'fLaC\000\000\000\042\020\000\020\000\000\000\000\000\000\000\012\304\102\360\000\000\000\000'
printf '\000\000\000\000\000\000\000\000\000\000\000\000\000\000\000\000'
wait
"#,
        )
        .unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut stalled = state.clone();
        stalled.live_audio_ffmpeg = tool;
        router(stalled)
    };
    let app = router(state);
    let live_path = format!(
        "/api/v1/items/{}/music-stream/{}",
        item.id, published.representation_id
    );
    let live_request = |query: &str, token: Option<&str>, range: Option<&str>| {
        let mut req = Request::builder().uri(format!("{live_path}?{query}"));
        if let Some(token) = token {
            req = req.header("authorization", format!("Bearer {token}"));
        }
        if let Some(range) = range {
            req = req.header("range", range);
        }
        req.body(Body::empty()).unwrap()
    };
    let live_flac = "track=1";
    for (router, token, query, status) in [
        (app.clone(), None, live_flac, StatusCode::UNAUTHORIZED),
        (
            separate,
            Some(viewer_token.as_str()),
            live_flac,
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (
            app.clone(),
            Some(viewer_token.as_str()),
            "track=1&mode=low_bandwidth&bitrate=257",
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let result = router
            .oneshot(live_request(query, token, None))
            .await
            .unwrap();
        assert_eq!(result.status(), status);
    }
    let original = app
        .clone()
        .oneshot(live_request(
            "track=1&mode=original",
            Some(&viewer_token),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(original.status(), StatusCode::OK);
    assert_eq!(original.headers()["content-type"], "audio/wav");
    assert_eq!(original.headers()["accept-ranges"], "bytes");
    let wave = axum::body::to_bytes(original.into_body(), 20000)
        .await
        .unwrap();
    assert_eq!(&wave[..4], b"RIFF");
    assert_eq!(&wave[8..12], b"WAVE");
    assert_eq!(&wave[22..28], &[2, 0, 0x44, 0xac, 0, 0]);
    assert_eq!(&wave[34..36], &[16, 0]);
    assert_eq!(&wave[44..], pcm.as_slice());
    let partial = app
        .clone()
        .oneshot(live_request(
            "track=1&mode=original",
            Some(&viewer_token),
            Some("bytes=49-77"),
        ))
        .await
        .unwrap();
    assert_eq!(partial.status(), StatusCode::PARTIAL_CONTENT);
    let bytes = axum::body::to_bytes(partial.into_body(), 32).await.unwrap();
    assert_eq!(&bytes[..], &pcm[5..34]);
    #[cfg(unix)]
    {
        let response = stalled
            .oneshot(live_request(live_flac, Some(&viewer_token), None))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let pids = std::fs::read_to_string(root.path().join("stalled-encoder.pid")).unwrap();
        let running = |pid: &str| {
            std::process::Command::new("kill")
                .args(["-0", pid])
                .output()
                .unwrap()
                .status
                .success()
        };
        assert_eq!(pids.split_whitespace().count(), 2);
        assert!(
            pids.split_whitespace().all(running),
            "both fixture processes must be alive before disconnect"
        );
        drop(response);
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while pids.split_whitespace().any(running) {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("disconnect should terminate and reap the live encoder");
    }
    let availability_path = format!("/api/v1/items/{}/music-tracks", item.id);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&availability_path)
                .header("authorization", format!("Bearer {viewer_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let availability: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        availability.as_array().unwrap().len(),
        collector_core::ConversionProfile::PRESETS.len()
    );
    assert_eq!(availability[0]["title"], "Track 01");
    assert_eq!(availability[0]["start_frame"], 0);
    assert_eq!(availability[0]["frame_count"], 2352);
    assert_eq!(availability[0]["state"]["status"], "unavailable");
    assert_eq!(
        availability[0]["can_prepare"], false,
        "viewer cannot prepare"
    );
    assert!(availability[0].get("selection").is_none());
    assert!(availability[0].get("job_id").is_none());
    let coverage_response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/items/{}/music-disc-coverage", item.id))
                .header("authorization", format!("Bearer {viewer_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(coverage_response.status(), StatusCode::OK);
    let coverage: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(coverage_response.into_body(), 64 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(coverage["sources"].as_array().unwrap().len(), 1);
    assert_eq!(coverage["sources"][0]["match_state"], "no_release");
    assert_eq!(coverage["sources"][0]["file_count"], 2);
    assert_eq!(coverage["sources"][0]["track_count"], 1);
    let cross_collection_prepare = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/v1/items/{other_item_id}/captures/{}/music-tracks/1/prepare",
                    published.capture_id
                ))
                .header("origin", "https://collector.example")
                .header("authorization", format!("Bearer {owner_token}"))
                .header("idempotency-key", "cross-collection-prepare")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "source_representation_id": published.representation_id,
                        "profile": {"codec": "flac"}
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cross_collection_prepare.status(), StatusCode::NOT_FOUND);
    let original_path = format!(
        "/api/v1/items/{}/representations/{}/1",
        item.id, published.representation_id
    );
    let original = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&original_path)
                .header("authorization", format!("Bearer {viewer_token}"))
                .header("range", "bytes=4-11")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(original.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(original.headers()["content-length"], "8");
    assert_eq!(
        original.headers()["etag"],
        format!("\"{}\"", Digest::sha256(&pcm).hex)
    );
    assert_eq!(
        axum::body::to_bytes(original.into_body(), 8)
            .await
            .unwrap()
            .as_ref(),
        &pcm[4..12]
    );
    let representation = published.representation_id;
    let length = pcm.len() as u64;
    let digest = Digest::sha256(&pcm).hex;
    let media_path = original_path;
    let cross_collection = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/items/{other_item_id}/representations/{representation}/1"
                ))
                .header("authorization", format!("Bearer {owner_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cross_collection.status(), StatusCode::NOT_FOUND);
    for (range, if_range, expected_status, expected_length) in [
        ("bytes=0-3", None, StatusCode::PARTIAL_CONTENT, 4),
        ("bytes=-4", None, StatusCode::PARTIAL_CONTENT, 4),
        ("bytes=4-", None, StatusCode::PARTIAL_CONTENT, length - 4),
        (
            "bytes=0-3",
            Some(format!("\"{digest}\"")),
            StatusCode::PARTIAL_CONTENT,
            4,
        ),
        (
            "bytes=0-3",
            Some("\"stale\"".into()),
            StatusCode::OK,
            length,
        ),
        (
            "bytes=0-3",
            Some(format!("W/\"{digest}\"")),
            StatusCode::OK,
            length,
        ),
    ] {
        let mut request = Request::builder()
            .uri(&media_path)
            .header("authorization", format!("Bearer {viewer_token}"))
            .header("range", range);
        if let Some(if_range) = if_range {
            request = request.header("if-range", if_range);
        }
        let response = app
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), expected_status, "{range}");
        assert_eq!(
            response.headers()["content-length"],
            expected_length.to_string(),
            "{range}"
        );
        assert_eq!(
            axum::body::to_bytes(response.into_body(), length as usize)
                .await
                .unwrap()
                .len() as u64,
            expected_length,
            "{range}"
        );
    }
    let unsatisfiable = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&media_path)
                .header("authorization", format!("Bearer {viewer_token}"))
                .header("range", format!("bytes={length}-"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unsatisfiable.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(
        unsatisfiable.headers()["content-range"],
        format!("bytes */{length}")
    );
}

#[tokio::test]
async fn music_derivative_http_availability_preparation_ranges_and_restart() {
    let Some(flac) = encoders::flac() else {
        return;
    };
    let PublishedDisc {
        root,
        mut state,
        store,
        owner,
        viewer,
        actor,
        item,
        other_item_id,
        pcm,
        published,
        ..
    } = published_disc();
    let tool = collector_providers::ConfiguredEncoder::probe(
        collector_providers::EncoderKind::Flac,
        &flac,
    )
    .unwrap();
    state.service = state.service.clone().with_audio_converter(Arc::new(
        collector_providers::ProcessAudioConverter::new(Some(tool), None).unwrap(),
    ));
    let service = state.service.clone();
    let (owner_token, _) = store.issue_session(owner, "owner browser").unwrap();
    let (viewer_token, _) = store.issue_session(viewer, "viewer browser").unwrap();
    let mut without_encoder = state.clone();
    without_encoder.service = without_encoder
        .service
        .clone()
        .with_audio_converter(Arc::new(
            collector_providers::ProcessAudioConverter::default(),
        ));
    let without_encoder = router(without_encoder);
    let ffmpeg = encoders::ffmpeg();
    if let Some(ffmpeg) = &ffmpeg {
        state.live_audio_ffmpeg = ffmpeg.clone();
    }
    let app = router(state);
    let live_path = format!(
        "/api/v1/items/{}/music-stream/{}",
        item.id, published.representation_id
    );
    let live_request = |query: &str, token: Option<&str>, range: Option<&str>| {
        let mut req = Request::builder().uri(format!("{live_path}?{query}"));
        if let Some(token) = token {
            req = req.header("authorization", format!("Bearer {token}"));
        }
        if let Some(range) = range {
            req = req.header("range", range);
        }
        req.body(Body::empty()).unwrap()
    };
    let live_flac = "track=1";
    if ffmpeg.is_some() {
        // Both listeners encode independently without running a durable job.
        let request = |query| {
            app.clone()
                .oneshot(live_request(query, Some(&viewer_token), None))
        };
        let (lossless, opus) = tokio::join!(
            request("track=1&mode=high_bandwidth&start_ms=10"),
            request("track=1&mode=low_bandwidth")
        );
        let lossless = lossless.unwrap();
        let opus = opus.unwrap();
        assert_eq!(lossless.status(), StatusCode::OK);
        assert_eq!(lossless.headers()["accept-ranges"], "none");
        assert_eq!(opus.status(), StatusCode::OK);
        assert_eq!(opus.headers()["content-type"], "audio/ogg; codecs=opus");
        let (lossless, opus) = tokio::join!(
            axum::body::to_bytes(lossless.into_body(), 65536),
            axum::body::to_bytes(opus.into_body(), 65536)
        );
        let opus = opus.unwrap();
        assert!(opus.starts_with(b"OggS") && opus.windows(8).any(|x| x == b"OpusHead"));
        let lossless = lossless.unwrap();
        // A piped encoder leaves the length unknown, and browsers then drop the
        // final short block; the stream must carry the exact frame count.
        let packed = u64::from_be_bytes(lossless[18..26].try_into().unwrap());
        assert_eq!(
            packed & ((1 << 36) - 1),
            (pcm.len() / 4 - 441) as u64,
            "live FLAC header must record the exact sample count"
        );
        let encoded = root.path().join("live-audio.flac");
        std::fs::write(&encoded, &lossless).unwrap();
        let decoded = std::process::Command::new(&flac)
            .args([
                "-d",
                "-c",
                "--force-raw-format",
                "--endian=little",
                "--sign=signed",
            ])
            .arg(encoded)
            .output()
            .unwrap();
        assert!(
            decoded.status.success(),
            "{}",
            String::from_utf8_lossy(&decoded.stderr)
        );
        assert_eq!(
            decoded.stdout,
            pcm[441 * 4..],
            "live FLAC must preserve the exact PCM suffix"
        );
    }
    let availability_path = format!("/api/v1/items/{}/music-tracks", item.id);
    let owner_rows = service.music_track_availability(&actor, item.id).unwrap();
    assert!(owner_rows[0].can_prepare);
    assert!(!owner_rows[1].can_prepare, "missing Opus tool");

    let prepare_path = format!(
        "/api/v1/items/{}/captures/{}/music-tracks/1/prepare",
        item.id, published.capture_id
    );
    let prepare_body = serde_json::json!({
        "source_representation_id": published.representation_id,
        "profile":{"codec":"flac"}
    })
    .to_string();
    let missing_opus = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(&prepare_path)
                .header("origin", "https://collector.example")
                .header("authorization", format!("Bearer {owner_token}"))
                .header("idempotency-key", "missing-http-opus")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "source_representation_id": published.representation_id,
                        "profile":{"codec":"opus","bitrate_kbps":96}
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_opus.status(), StatusCode::SERVICE_UNAVAILABLE);
    let accepted = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(&prepare_path)
                .header("origin", "https://collector.example")
                .header("authorization", format!("Bearer {owner_token}"))
                .header("idempotency-key", "prepare-http-flac")
                .header("content-type", "application/json")
                .body(Body::from(prepare_body.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(accepted.status(), StatusCode::ACCEPTED);
    let accepted_bytes = axum::body::to_bytes(accepted.into_body(), 4096)
        .await
        .unwrap();
    // A lost response can be retried after tools are removed/reconfigured. The
    // receipt must bind HTTP input, not the newly resolved tool report.
    for (body, status) in [
        (prepare_body.clone(), StatusCode::ACCEPTED),
        (
            serde_json::json!({"source_representation_id": published.representation_id,
            "profile": {"codec":"opus", "bitrate_kbps":96}})
            .to_string(),
            StatusCode::CONFLICT,
        ),
    ] {
        let replay = without_encoder
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(&prepare_path)
                    .header("origin", "https://collector.example")
                    .header("authorization", format!("Bearer {owner_token}"))
                    .header("idempotency-key", "prepare-http-flac")
                    .header("content-type", "application/json")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(replay.status(), status);
        if status == StatusCode::ACCEPTED {
            assert_eq!(
                axum::body::to_bytes(replay.into_body(), 4096)
                    .await
                    .unwrap(),
                accepted_bytes
            );
        }
    }
    drop(without_encoder);
    let preparing = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&availability_path)
                .header("authorization", format!("Bearer {viewer_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let preparing: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(preparing.into_body(), 64 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(preparing[0]["state"]["status"], "preparing");
    service.run_next_job("http-real-flac").unwrap();
    let available = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&availability_path)
                .header("authorization", format!("Bearer {viewer_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let available: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(available.into_body(), 64 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(available[0]["state"]["status"], "available");
    assert_eq!(available[0]["state"]["media_type"], "audio/flac");
    let passthrough = app
        .clone()
        .oneshot(live_request(
            live_flac,
            Some(&viewer_token),
            Some("bytes=0-3"),
        ))
        .await
        .unwrap();
    assert_eq!(passthrough.status(), StatusCode::PARTIAL_CONTENT);
    let selected_representation = available[0]["state"]["representation_id"].as_str().unwrap();
    assert_eq!(
        passthrough.headers()["x-collector-playback-check"],
        format!(
            "/api/v1/items/{}/representations/{selected_representation}/0",
            item.id
        )
    );
    assert_eq!(
        axum::body::to_bytes(passthrough.into_body(), 16)
            .await
            .unwrap()
            .as_ref(),
        b"fLaC"
    );
    let (opus_source, _) = service
        .music_stream(
            &actor,
            item.id,
            published.representation_id,
            collector_app::MusicStreamRequest {
                coordinate: collector_app::StreamCoordinate::Track(1),
                codec: collector_app::StreamCodec::Opus(113),
                start_ms: 0,
            },
            &|| Ok(()),
        )
        .unwrap();
    assert!(matches!(
        opus_source,
        collector_app::StreamInput::Pcm(_, 2352)
    ));
    let export_path = format!(
        "/api/v1/items/{}/music-exports/{}/1",
        item.id, published.representation_id
    );
    let export_request = || {
        Request::builder()
            .uri(&export_path)
            .header("authorization", format!("Bearer {viewer_token}"))
            .body(Body::empty())
            .unwrap()
    };
    let first_export = app.clone().oneshot(export_request()).await.unwrap();
    assert_eq!(first_export.status(), StatusCode::OK);
    assert!(
        first_export.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .ends_with(".flac")
    );
    let second_export = app.clone().oneshot(export_request()).await.unwrap();
    assert_eq!(second_export.status(), StatusCode::OK);
    let busy = app.clone().oneshot(export_request()).await.unwrap();
    assert_eq!(busy.status(), StatusCode::SERVICE_UNAVAILABLE);
    drop(first_export);
    let next_export = app.clone().oneshot(export_request()).await.unwrap();
    assert_eq!(next_export.status(), StatusCode::OK);
    drop(second_export);
    drop(next_export);
    let album_zip_path = format!("/api/v1/items/{}/music-exports/album.zip", item.id);
    let album_zip = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&album_zip_path)
                .header("authorization", format!("Bearer {viewer_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(album_zip.status(), StatusCode::OK);
    assert_eq!(album_zip.headers()["content-type"], "application/zip");
    assert_eq!(album_zip.headers()["cache-control"], "private, no-store");
    assert!(
        album_zip.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .ends_with(".zip")
    );
    let zip_bytes = axum::body::to_bytes(album_zip.into_body(), 10 * 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(&zip_bytes[..4], b"PK\x03\x04");
    assert_eq!(
        &zip_bytes[zip_bytes.len() - 22..zip_bytes.len() - 18],
        b"PK\x05\x06"
    );
    let eocd = &zip_bytes[zip_bytes.len() - 22..];
    let cd_count = u16::from_le_bytes(eocd[10..12].try_into().unwrap());
    let cd_offset = u32::from_le_bytes(eocd[16..20].try_into().unwrap()) as usize;
    assert!(cd_count >= 1);
    let cdh = &zip_bytes[cd_offset..];
    assert_eq!(&cdh[..4], b"PK\x01\x02");
    let entry_size = u32::from_le_bytes(cdh[20..24].try_into().unwrap()) as usize;
    let name_len = u16::from_le_bytes(cdh[28..30].try_into().unwrap()) as usize;
    let entry_name = std::str::from_utf8(&cdh[46..46 + name_len]).unwrap();
    assert!(
        entry_name.ends_with(".flac"),
        "unexpected entry {entry_name}"
    );
    let lfh_offset = u32::from_le_bytes(cdh[42..46].try_into().unwrap()) as usize;
    let lfh_name_len = u16::from_le_bytes(
        zip_bytes[lfh_offset + 26..lfh_offset + 28]
            .try_into()
            .unwrap(),
    ) as usize;
    let lfh_extra_len = u16::from_le_bytes(
        zip_bytes[lfh_offset + 28..lfh_offset + 30]
            .try_into()
            .unwrap(),
    ) as usize;
    let data_start = lfh_offset + 30 + lfh_name_len + lfh_extra_len;
    let flac_entry = &zip_bytes[data_start..data_start + entry_size];
    assert_eq!(&flac_entry[..4], b"fLaC");
    assert_eq!(
        &zip_bytes[data_start + entry_size..data_start + entry_size + 4],
        b"PK\x07\x08"
    );
    let expected_album_tag = format!("ALBUM={}", item.title);
    assert!(
        flac_entry
            .windows(expected_album_tag.len())
            .any(|w| w == expected_album_tag.as_bytes()),
        "expected Vorbis ALBUM tag in zipped FLAC"
    );
    let missing_opus_zip = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("{album_zip_path}?opus_bitrate_kbps=128"))
                .header("authorization", format!("Bearer {viewer_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_opus_zip.status(), StatusCode::SERVICE_UNAVAILABLE);
    let representation = available[0]["state"]["representation_id"].as_str().unwrap();
    let length = available[0]["state"]["length"].as_u64().unwrap();
    let digest = available[0]["state"]["digest"]["hex"].as_str().unwrap();
    let media_path = format!(
        "/api/v1/items/{}/representations/{representation}/0",
        item.id
    );
    let full = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&media_path)
                .header("authorization", format!("Bearer {viewer_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(full.status(), StatusCode::OK);
    assert_eq!(full.headers()["content-length"], length.to_string());
    assert_eq!(full.headers()["etag"], format!("\"{digest}\""));
    let full_bytes = axum::body::to_bytes(full.into_body(), length as usize)
        .await
        .unwrap();
    assert_eq!(&full_bytes[..4], b"fLaC");
    assert_eq!(Digest::sha256(&full_bytes).hex, digest);
    let cross_collection = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/items/{other_item_id}/representations/{representation}/0"
                ))
                .header("authorization", format!("Bearer {owner_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cross_collection.status(), StatusCode::NOT_FOUND);
    for (range, if_range, expected_status, expected_length) in [
        ("bytes=0-3", None, StatusCode::PARTIAL_CONTENT, 4),
        ("bytes=-4", None, StatusCode::PARTIAL_CONTENT, 4),
        ("bytes=4-", None, StatusCode::PARTIAL_CONTENT, length - 4),
        (
            "bytes=0-3",
            Some(format!("\"{digest}\"")),
            StatusCode::PARTIAL_CONTENT,
            4,
        ),
        (
            "bytes=0-3",
            Some("\"stale\"".into()),
            StatusCode::OK,
            length,
        ),
        (
            "bytes=0-3",
            Some(format!("W/\"{digest}\"")),
            StatusCode::OK,
            length,
        ),
    ] {
        let mut request = Request::builder()
            .uri(&media_path)
            .header("authorization", format!("Bearer {viewer_token}"))
            .header("range", range);
        if let Some(if_range) = if_range {
            request = request.header("if-range", if_range);
        }
        let response = app
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), expected_status, "{range}");
        assert_eq!(
            response.headers()["content-length"],
            expected_length.to_string(),
            "{range}"
        );
        assert_eq!(
            axum::body::to_bytes(response.into_body(), length as usize)
                .await
                .unwrap()
                .len() as u64,
            expected_length,
            "{range}"
        );
    }
    let unsatisfiable = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&media_path)
                .header("authorization", format!("Bearer {viewer_token}"))
                .header("range", format!("bytes={length}-"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unsatisfiable.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(
        unsatisfiable.headers()["content-range"],
        format!("bytes */{length}")
    );

    drop(app);
    drop(service);
    drop(store);
    let reopened =
        Arc::new(Store::open(root.path().join("archive"), root.path().join("state")).unwrap());
    let mut registry = collector_modules::Registry::default();
    registry.register(Box::new(AbsentFixtureModule)).unwrap();
    let mut restarted = AppState::new_with_registry(
        reopened.clone(),
        Pairing {
            server_id: reopened.server_id().unwrap(),
            certificate_pem: String::new(),
            certificate_sha256: String::new(),
            endpoints: vec![],
        },
        Arc::new(registry),
    );
    // The restarted fixture must retain the original fixture's media listener policy.
    restarted.direct_media = true;
    let restarted = router(restarted);
    let retained = restarted
        .clone()
        .oneshot(
            Request::builder()
                .uri(&availability_path)
                .header("authorization", format!("Bearer {owner_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(retained.status(), StatusCode::OK);
    let retained: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(retained.into_body(), 64 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(retained[0]["state"]["status"], "available");
    assert!(
        retained
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["can_prepare"] == false)
    );
    let retained_media = restarted
        .clone()
        .oneshot(
            Request::builder()
                .uri(&media_path)
                .header("authorization", format!("Bearer {owner_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(retained_media.status(), StatusCode::OK);
    let capture = collector_app::Catalog::capture(reopened.as_ref(), published.capture_id).unwrap();
    let derivative = capture
        .representations
        .iter()
        .find(|value| value.id.to_string() == representation)
        .unwrap();
    let derivative_path = std::fs::read_dir(root.path().join("archive/collections"))
        .unwrap()
        .map(|entry| {
            entry
                .unwrap()
                .path()
                .join("captures")
                .join(capture.id.to_string())
                .join("payload")
                .join(representation)
                .join(&derivative.files[0].name)
        })
        .find(|path| path.exists())
        .expect("prepared FLAC payload in the test archive");
    let mut altered = std::fs::read(&derivative_path).unwrap();
    altered[0] ^= 1;
    std::fs::write(&derivative_path, &altered).unwrap();
    let lightweight_head = restarted
        .clone()
        .oneshot(
            Request::builder()
                .method("HEAD")
                .uri(&media_path)
                .header("authorization", format!("Bearer {owner_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(lightweight_head.status(), StatusCode::OK);
    // Media reads serve the requested bytes without a whole-payload hash.
    // A same-length mutation is observable content, not an HTTP integrity check.
    let changed_get = restarted
        .clone()
        .oneshot(
            Request::builder()
                .uri(&media_path)
                .header("authorization", format!("Bearer {owner_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(changed_get.status(), StatusCode::OK);
    assert_eq!(
        axum::body::to_bytes(changed_get.into_body(), altered.len())
            .await
            .unwrap()
            .as_ref(),
        altered
    );
    std::fs::remove_file(&derivative_path).unwrap();
    let missing_get = restarted
        .oneshot(
            Request::builder()
                .uri(&media_path)
                .header("authorization", format!("Bearer {owner_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_get.status(), StatusCode::CONFLICT);
    let failure: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(missing_get.into_body(), 4096)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(failure["error"]["code"], "prepared_media_invalid");
}

#[tokio::test]
async fn annotated_contract_covers_api_and_is_not_served_as_public_ui() {
    let document = serde_json::to_value(openapi()).unwrap();
    assert_eq!(document["openapi"], "3.1.0");
    let paths = document["paths"].as_object().unwrap();
    assert!(paths.contains_key("/api/v1/imports"));
    assert!(paths.values().all(|path| {
        path.as_object().is_some_and(|operations| {
            operations.values().all(|operation| {
                operation
                    .get("responses")
                    .and_then(serde_json::Value::as_object)
                    .is_some_and(|responses| !responses.is_empty())
            })
        })
    }));
    for path in paths.values() {
        for operation in path.as_object().unwrap().values() {
            if let Some(body) = operation.get("requestBody") {
                assert!(body["x-body-limit-bytes"].as_u64().is_some());
            }
            for response in operation["responses"].as_object().unwrap().values() {
                if response.get("$ref").is_none() {
                    assert!(
                        response["description"].is_string(),
                        "OpenAPI 3.1 response is missing its required description"
                    );
                }
            }
        }
    }
    assert!(
        document["components"]["schemas"]["PresentedCapture"]["properties"]
            .get("legacy_payload_locator")
            .is_none()
    );

    let (_root, state) = state();
    let response = router(state)
        .oneshot(
            Request::builder()
                .uri("/api/openapi.v1.json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn unavailable_module_is_preserved_and_presented_as_non_executable() {
    let (_root, mut state) = state();
    state.ingress = Ingress::Private;
    let user = state
        .store
        .create_user("owner", "a long owner password", true)
        .unwrap();
    let actor = Principal {
        user_id: user,
        administrator: true,
        device_id: None,
    };
    let mut creation_registry = collector_modules::Registry::builtins();
    creation_registry
        .register(Box::new(AbsentFixtureModule))
        .unwrap();
    state.service =
        collector_app::CollectionService::new(state.store.clone(), Arc::new(creation_registry));
    let collection = state
        .service
        .create_collection(
            &test_authentication(&actor),
            CreateCollectionCommand {
                name: "Unknown data".into(),
                module: ModuleId("org.example.absent".into()),
            },
            &command(),
        )
        .unwrap();
    let item = Item {
        purchase_orders: vec![],
        lifecycle: Default::default(),
        id: ItemId::new(),
        collection_id: collection.id,
        revision: Revision(0),
        title: "Opaque record".into(),
        subtitle: String::new(),
        domain: ModuleData {
            module: ModuleId("org.example.absent".into()),
            schema_version: 8,
            payload: RawJson::from_json(r#"{"z":1e+02,"a":null}"#).unwrap(),
        },
        identity: IdentityState::Unidentified,
        translations: vec![],
        identifiers: vec![],
        specimens: vec![],
        wishlist: true,
        captures: vec![],
        assets: vec![],
        metadata: MetadataState::default(),
        deleted: false,
        updated_at: chrono::Utc::now(),
    };
    let saved = state
        .service
        .save_item(&actor, item.id, item.into(), Revision(0), &command())
        .unwrap();
    let png = [
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 4,
        0, 0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 100, 248, 15, 0, 1, 5,
        1, 1, 39, 24, 227, 102, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    let saved = state
        .service
        .publish_cover(
            &actor,
            saved.id,
            saved.revision,
            &png,
            "Preserved cover".into(),
            &command(),
        )
        .unwrap();
    let asset_id = saved.assets[0].id;
    state.service = collector_app::CollectionService::new(
        state.store.clone(),
        Arc::new(collector_modules::Registry::builtins()),
    );
    let mut rejected = collector_app::SaveItemCommand::from(saved.clone());
    rejected.title = "Must remain read-only".into();
    assert!(matches!(
        state
            .service
            .save_item(&actor, saved.id, rejected, saved.revision, &command()),
        Err(Error::Unavailable(_))
    ));
    assert!(
        state
            .service
            .asset(&actor, saved.id, asset_id, true)
            .is_ok()
    );
    let (token, _) = state.store.issue_session(user, "test").unwrap();
    let response = router(state)
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/items/{}", saved.id))
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["presentation"]["available"], false);
    assert_eq!(body["effective_permissions"]["can_curate"], false);
    assert_eq!(body["content_permissions"]["can_edit"], false);
    assert_eq!(body["content_permissions"]["status"], "owner_unavailable");
    assert!(body["presentation"]["limitations"][0].is_string());
    assert!(
        String::from_utf8(bytes.to_vec())
            .unwrap()
            .contains(r#""z":1e+02,"a":null"#)
    );
}

#[tokio::test]
async fn integrity_endpoint_enqueues_a_durable_job_instead_of_doing_request_work() {
    let (_root, mut state) = state();
    state.ingress = Ingress::Private;
    let user = state
        .store
        .create_user("owner", "a long owner password", true)
        .unwrap();
    let actor = Principal {
        user_id: user,
        administrator: true,
        device_id: None,
    };
    let collection = state
        .service
        .create_collection(
            &test_authentication(&actor),
            typed_collection("Durable work"),
            &command(),
        )
        .unwrap();
    let item = Item {
        purchase_orders: vec![],
        lifecycle: Default::default(),
        id: ItemId::new(),
        collection_id: collection.id,
        revision: Revision(0),
        title: "Queued verification".into(),
        subtitle: String::new(),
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
        updated_at: chrono::Utc::now(),
    };
    let saved = state
        .service
        .save_item(&actor, item.id, item.into(), Revision(0), &command())
        .unwrap();
    let upload = state
        .service
        .create_upload(
            &actor,
            saved.id,
            saved.revision,
            vec![UploadFile {
                visibility: Default::default(),
                name: "fixture.bin".into(),
                bytes: ByteLength(4),
                sha256: None,
            }],
            &command(),
        )
        .unwrap();
    state
        .service
        .upload_chunk(&actor, upload.id, 0, 0, b"data")
        .unwrap();
    state
        .service
        .commit_upload(&actor, upload.id, &command())
        .unwrap();
    let (token, _) = state.store.issue_session(user, "browser").unwrap();
    let service = state.service.clone();
    let response = router(state)
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/items/{}/verify", saved.id))
                .header("origin", "https://collector.example")
                .header("authorization", format!("Bearer {token}"))
                .header("idempotency-key", "durable-integrity-http")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let bytes = axum::body::to_bytes(response.into_body(), 8192)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let job: JobId = body["job_id"].as_str().unwrap().parse().unwrap();
    assert_eq!(
        service
            .jobs(&actor)
            .unwrap()
            .into_iter()
            .find(|candidate| candidate.id == job)
            .unwrap()
            .state,
        JobState::Queued
    );
    assert!(service.run_next_job("http-test-worker").unwrap());
}

#[tokio::test]
async fn job_routes_are_submitter_scoped_idempotent_and_secret_free() {
    let (_root, mut state) = state();
    state.ingress = Ingress::Private;
    let owner = state
        .store
        .create_user("job-owner", "a long owner password", false)
        .unwrap();
    let other_admin = state
        .store
        .create_user("other-admin", "a long admin password", true)
        .unwrap();
    let job = JobId::new();
    state
        .store
        .enqueue_job(JobSpec {
            frozen_input: None,
            id: job,
            user_id: owner,
            collection_id: None,
            item_id: None,
            kind: "fixture".into(),
            phase: "queued".into(),
            total_units: 2,
            request: serde_json::json!({"secret_request":"do-not-return"}),
        })
        .unwrap();
    let (owner_token, _) = state.store.issue_session(owner, "browser").unwrap();
    let (admin_token, _) = state.store.issue_session(other_admin, "browser").unwrap();
    let app = router(state);

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/jobs?limit=1")
                .header("authorization", format!("Bearer {owner_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 16 * 1024)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["items"][0]["id"], job.to_string());
    let serialized = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(!serialized.contains("secret_request"));
    assert!(!serialized.contains("claim_token"));
    assert!(!serialized.contains("worker_instance"));

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/jobs/{job}"))
                .header("authorization", format!("Bearer {admin_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    for _ in 0..2 {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/v1/jobs/{job}/cancel"))
                    .header("origin", "https://collector.example")
                    .header("authorization", format!("Bearer {owner_token}"))
                    .header("idempotency-key", "cancel-same-job")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 16 * 1024)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["state"], "cancelled");
        assert_eq!(body["cancellable"], false);
    }
}

#[tokio::test]
async fn viewer_item_dto_omits_private_fields_and_admin_without_grant_is_denied() {
    let (_root, mut state) = state();
    state.ingress = Ingress::Private;
    let owner = state
        .store
        .create_user("read-model-owner", "a long owner password", true)
        .unwrap();
    let viewer = state
        .store
        .create_user("read-model-viewer", "a long viewer password", false)
        .unwrap();
    let curator = state
        .store
        .create_user("read-model-curator", "a long curator password", false)
        .unwrap();
    let ungranted_admin = state
        .store
        .create_user("ungranted-admin", "a long admin password", true)
        .unwrap();
    let owner_actor = Principal {
        user_id: owner,
        administrator: true,
        device_id: None,
    };
    let collection = state
        .service
        .create_collection(
            &test_authentication(&owner_actor),
            typed_collection("Read model firewall"),
            &command(),
        )
        .unwrap();
    state
        .service
        .grant(
            &test_authentication(&owner_actor),
            collection.id,
            viewer,
            Role::Viewer,
            &command(),
        )
        .unwrap();
    state
        .service
        .grant(
            &test_authentication(&owner_actor),
            collection.id,
            curator,
            Role::Curator,
            &command(),
        )
        .unwrap();
    let item_id = ItemId::new();
    let item = Item {
        purchase_orders: vec![],
        lifecycle: Default::default(),
        id: item_id,
        collection_id: collection.id,
        revision: Revision(0),
        title: "Viewer-safe title".into(),
        subtitle: String::new(),
        domain: ModuleData {
            module: ModuleId("org.junk.music".into()),
            schema_version: 1,
            payload: RawJson::from_json(r#"{"private_raw_marker":"do-not-serialize"}"#).unwrap(),
        },
        identity: IdentityState::Unidentified,
        translations: vec![],
        identifiers: vec![],
        specimens: vec![Specimen {
            id: SpecimenId::new(),
            label: "Owned copy".into(),
            condition: Condition::Good,
            ownership: Ownership::Owned,
            possession: Possession::Present,
            components: vec![],
            acquisition: Some(Acquisition {
                date: None,
                cost: None,
                source: Some("private shop marker".into()),
                coordinates: None,
            }),
            private_notes: Some("private note marker".into()),
            loans: vec![Loan {
                id: LoanId::new(),
                contact: "private contact marker".into(),
                lent_at: chrono::NaiveDate::from_ymd_opt(2026, 8, 1).unwrap(),
                due_at: Some(chrono::NaiveDate::from_ymd_opt(2026, 8, 8).unwrap()),
                returned_at: Some(chrono::NaiveDate::from_ymd_opt(2026, 8, 4).unwrap()),
            }],
        }],
        wishlist: false,
        captures: vec![],
        assets: vec![],
        metadata: MetadataState {
            candidates: vec![],
            selected: Some("private provider marker".into()),
            overrides: Default::default(),
        },
        deleted: false,
        updated_at: chrono::Utc::now(),
    };
    // Seed a trusted stored record with provider metadata; the public item
    // command intentionally cannot submit this server-owned state.
    let saved = Catalog::save(&*state.store, item, Revision(0)).unwrap();
    let png = [
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 4,
        0, 0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 100, 248, 15, 0, 1, 5,
        1, 1, 39, 24, 227, 102, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    let saved = state
        .service
        .publish_cover(
            &owner_actor,
            saved.id,
            saved.revision,
            &png,
            "private asset marker".into(),
            &command(),
        )
        .unwrap();
    let private_asset_id = saved.assets[0].id;
    state
        .service
        .update_asset(
            &owner_actor,
            private_asset_id,
            Revision(1),
            collector_app::UpdateAssetCommand {
                visibility: Visibility::Curators,
                alt_text: "private asset marker".into(),
            },
            &command(),
        )
        .unwrap();
    let upload_bytes = b"read-model-evidence-fixture";
    let upload = state
        .service
        .create_upload(
            &owner_actor,
            saved.id,
            saved.revision,
            vec![UploadFile {
                visibility: Default::default(),
                name: "fixture.bin".into(),
                bytes: ByteLength(upload_bytes.len() as u64),
                sha256: None,
            }],
            &command(),
        )
        .unwrap();
    state
        .service
        .upload_chunk(&owner_actor, upload.id, 0, 0, upload_bytes)
        .unwrap();
    let saved = state
        .service
        .commit_upload(&owner_actor, upload.id, &command())
        .unwrap();
    let (viewer_token, _) = state.store.issue_session(viewer, "browser").unwrap();
    let (curator_token, _) = state.store.issue_session(curator, "browser").unwrap();
    let (admin_token, _) = state
        .store
        .issue_session(ungranted_admin, "browser")
        .unwrap();
    let viewer_actor = Principal {
        user_id: viewer,
        administrator: false,
        device_id: None,
    };
    assert!(matches!(
        state.service.upload(&viewer_actor, upload.id),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        state
            .service
            .asset(&viewer_actor, saved.id, private_asset_id, false),
        Err(Error::Forbidden)
    ));
    let app = router(state);

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/items/{}", saved.id))
                .header("authorization", format!("Bearer {viewer_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    for private_marker in [
        "private_raw_marker",
        "do-not-serialize",
        "private shop marker",
        "private note marker",
        "private contact marker",
        "private provider marker",
    ] {
        assert!(
            !text.contains(private_marker),
            "viewer response leaked {private_marker}: {text}"
        );
    }
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert!(body["domain"].get("payload").is_none());
    assert!(body.get("metadata").is_none());
    assert!(body["specimens"][0].get("acquisition").is_none());
    assert!(body["specimens"][0].get("private_notes").is_none());
    assert!(body["specimens"][0].get("loans").is_none());
    assert_eq!(body["effective_permissions"]["can_browse"], true);
    assert_eq!(body["effective_permissions"]["can_curate"], false);
    assert_eq!(body["effective_permissions"]["can_manage_access"], false);
    assert_eq!(body["presentation"]["values"], serde_json::json!([]));
    assert!(body["captures"][0].get("legacy_payload_locator").is_none());

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/items?collection_id={}", collection.id))
                .header("authorization", format!("Bearer {viewer_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(!text.contains("private shop marker"));
    assert!(!text.contains("private note marker"));
    assert!(!text.contains("private contact marker"));
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    for field in ["acquisition", "private_notes", "loans"] {
        assert!(
            body["items"][0]["specimens"][0].get(field).is_none(),
            "browse DTO serialized private specimen field {field}"
        );
    }

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/items/{}/evidence", saved.id))
                .header("authorization", format!("Bearer {viewer_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let evidence: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(evidence[0]["kind"], "integrity");
    assert_eq!(evidence[0]["outcome"], "passed");
    for private_field in [
        "inputs",
        "implementation",
        "implementation_version",
        "catalog",
        "details",
    ] {
        assert!(evidence[0].get(private_field).is_none());
    }

    for private_path in [
        format!("/api/v1/uploads/{}", upload.id),
        format!("/api/v1/items/{}/assets/{private_asset_id}", saved.id),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(private_path)
                    .header("authorization", format!("Bearer {viewer_token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/items/{}", saved.id))
                .header("authorization", format!("Bearer {curator_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        body["domain"]["payload"]["private_raw_marker"],
        "do-not-serialize"
    );
    assert!(body.get("metadata").is_none());
    assert_eq!(body["specimens"][0]["private_notes"], "private note marker");
    assert_eq!(
        body["specimens"][0]["loans"][0]["contact"],
        "private contact marker"
    );
    assert_eq!(body["effective_permissions"]["can_curate"], true);
    assert_eq!(body["effective_permissions"]["can_manage_access"], false);
    assert!(body["captures"][0].get("legacy_payload_locator").is_none());

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/items/{}", saved.id))
                .header("authorization", format!("Bearer {admin_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    // Someone with no access to the collection can't tell an entry that
    // exists from one that doesn't: same status, same body, for reads and
    // writes alike.
    let answer = |method: &'static str, path: String, token: String| {
        let app = app.clone();
        async move {
            let response = app
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(path)
                        .header("origin", "https://collector.example")
                        .header("authorization", format!("Bearer {token}"))
                        .header("idempotency-key", ItemId::new().to_string())
                        .header("content-type", "application/json")
                        .body(Body::from("{\"expected_revision\":1}"))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let body = axum::body::to_bytes(response.into_body(), 8192)
                .await
                .unwrap();
            (status, body)
        }
    };
    let missing = ItemId::new();
    for (method, suffix) in [("GET", ""), ("POST", "/remove"), ("POST", "/purge")] {
        let existing = answer(
            method,
            format!("/api/v1/items/{}{suffix}", saved.id),
            admin_token.clone(),
        )
        .await;
        let absent = answer(
            method,
            format!("/api/v1/items/{missing}{suffix}"),
            admin_token.clone(),
        )
        .await;
        assert_eq!(existing.0, StatusCode::NOT_FOUND, "{method} {suffix}");
        assert_eq!(existing, absent, "{method} {suffix}");
    }
    // A viewer can see the entry, so is told they lack the role to change it.
    let edit = answer(
        "POST",
        format!("/api/v1/items/{}/remove", saved.id),
        viewer_token.clone(),
    )
    .await;
    assert_eq!(edit.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn asset_routes_filter_metadata_and_bytes_before_role_aware_artwork_selection() {
    let (_root, mut state) = state();
    state.exposure.public_curation = true;
    let owner = state
        .store
        .create_user("asset-owner", "a long owner password", true)
        .unwrap();
    let viewer = state
        .store
        .create_user("asset-viewer", "a long viewer password", false)
        .unwrap();
    let stranger = state
        .store
        .create_user("asset-stranger", "a long stranger password", false)
        .unwrap();
    let owner_actor = Principal {
        user_id: owner,
        administrator: true,
        device_id: None,
    };
    let collection = state
        .service
        .create_collection(
            &test_authentication(&owner_actor),
            typed_collection("Asset authorization"),
            &command(),
        )
        .unwrap();
    state
        .service
        .grant(
            &test_authentication(&owner_actor),
            collection.id,
            viewer,
            Role::Viewer,
            &command(),
        )
        .unwrap();
    let other_collection = state
        .service
        .create_collection(
            &test_authentication(&owner_actor),
            typed_collection("Other asset collection"),
            &command(),
        )
        .unwrap();
    let item = Catalog::save(
        &*state.store,
        Item {
            purchase_orders: vec![],
            lifecycle: Default::default(),
            id: ItemId::new(),
            collection_id: collection.id,
            revision: Revision(0),
            title: "Inherited art item".into(),
            subtitle: String::new(),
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
            updated_at: chrono::Utc::now(),
        },
        Revision(0),
    )
    .unwrap();
    let (owner_token, _) = state.store.issue_session(owner, "owner browser").unwrap();
    let (viewer_token, _) = state.store.issue_session(viewer, "viewer browser").unwrap();
    let (stranger_token, _) = state
        .store
        .issue_session(stranger, "stranger browser")
        .unwrap();
    let app = router(state);
    let png = [
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 4,
        0, 0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 100, 248, 15, 0, 1, 5,
        1, 1, 39, 24, 227, 102, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/v1/collections/{}/assets?subject_kind=item&subject_id={}&kind=cover&visibility=shared&alt_text=Inherited%20cover",
                    collection.id, item.id
                ))
                .header("authorization", format!("Bearer {owner_token}"))
                .header("origin", "https://collector.example")
                .header("idempotency-key", "http-work-asset")
                .header("content-type", "application/octet-stream")
                .body(Body::from(png.to_vec()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let created: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let asset_id: AssetId = created["id"].as_str().unwrap().parse().unwrap();
    assert_eq!(created["revision"], 1);
    assert_eq!(created["visibility"], "shared");
    assert!(created.get("original").is_some());
    assert!(created.get("thumbnail").is_some());

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/collections/{}/assets/{asset_id}",
                    collection.id
                ))
                .header("authorization", format!("Bearer {viewer_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let viewer_asset: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert!(viewer_asset.get("visibility").is_none());
    assert!(viewer_asset.get("original").is_none());
    assert!(viewer_asset.get("thumbnail").is_none());
    assert_eq!(viewer_asset["alt_text"], "Inherited cover");
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/collections/{}/assets/{asset_id}",
                    other_collection.id
                ))
                .header("authorization", format!("Bearer {owner_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    for path in [
        format!(
            "/api/v1/collections/{}/assets/{asset_id}/original",
            collection.id
        ),
        format!(
            "/api/v1/collections/{}/assets/{asset_id}/thumbnail",
            collection.id
        ),
        format!("/api/v1/items/{}/assets/{asset_id}", item.id),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header("authorization", format!("Bearer {viewer_token}"))
                    .header("range", "bytes=0-7")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    }
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/items/{}", item.id))
                .header("authorization", format!("Bearer {viewer_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let presented: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(presented["primary_artwork"], asset_id.to_string());
    assert_eq!(presented["assets"][0]["subject"]["kind"], "item");

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!(
                    "/api/v1/collections/{}/assets/{asset_id}/metadata",
                    collection.id
                ))
                .header("authorization", format!("Bearer {owner_token}"))
                .header("origin", "https://collector.example")
                .header("idempotency-key", "http-private-asset")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&serde_json::json!({
                        "expected_revision": 1,
                        "command": {"visibility":"curators","alt_text":"Private cover marker"}
                    }))
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let updated: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(updated["revision"], 2);
    assert_eq!(updated["subject"], created["subject"]);

    for path in [
        format!("/api/v1/collections/{}/assets/{asset_id}", collection.id),
        format!(
            "/api/v1/collections/{}/assets/{asset_id}/original",
            collection.id
        ),
        format!(
            "/api/v1/collections/{}/assets/{asset_id}/thumbnail",
            collection.id
        ),
        format!("/api/v1/items/{}/assets/{asset_id}", item.id),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header("authorization", format!("Bearer {viewer_token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/items/{}", item.id))
                .header("authorization", format!("Bearer {viewer_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let viewer_item: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert!(viewer_item.get("primary_artwork").is_none());
    assert_eq!(viewer_item["assets"], serde_json::json!([]));
    assert!(
        !String::from_utf8(body.to_vec())
            .unwrap()
            .contains("Private cover marker")
    );

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/collections/{}/assets/{asset_id}",
                    collection.id
                ))
                .header("authorization", format!("Bearer {stranger_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/v1/collections/{}/assets/{asset_id}/archive?expected_revision=2",
                    collection.id
                ))
                .header("authorization", format!("Bearer {owner_token}"))
                .header("origin", "https://collector.example")
                .header("idempotency-key", "http-tombstone-asset")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap()["archived"],
        true
    );
    // The thumbnail stays readable for curators (checked below, with a hidden
    // cover), so they can see what they would delete.
    for path in [
        format!("/api/v1/collections/{}/assets/{asset_id}", collection.id),
        format!(
            "/api/v1/collections/{}/assets/{asset_id}/original",
            collection.id
        ),
        format!("/api/v1/items/{}/assets/{asset_id}", item.id),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header("authorization", format!("Bearer {owner_token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
    let response=app.clone().oneshot(Request::builder().method("POST").uri(format!("/api/v1/collections/{}/assets?subject_kind=item&subject_id={}&kind=document&visibility=shared",collection.id,item.id)).header("authorization",format!("Bearer {owner_token}")).header("origin","https://collector.example").header("idempotency-key","http-document").body(Body::from("日本語 <b>plain text</b>")).unwrap()).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let document: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let doc = document["id"].as_str().unwrap();
    for (scope, token, expected) in [
        (collection.id, &viewer_token, StatusCode::OK),
        (collection.id, &stranger_token, StatusCode::NOT_FOUND),
        (other_collection.id, &owner_token, StatusCode::NOT_FOUND),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/v1/collections/{scope}/assets/{doc}/text-preview"
                    ))
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), expected);
        if expected == StatusCode::OK {
            let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
                .await
                .unwrap();
            let preview: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(preview["text"], "日本語 <b>plain text</b>");
            assert_eq!(preview["truncated"], false);
        }
    }
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/collections/{}/assets/{doc}/original",
                    collection.id
                ))
                .header("authorization", format!("Bearer {viewer_token}"))
                .header("range", "bytes=0-8")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        response.headers()["content-type"],
        "text/plain; charset=utf-8"
    );
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    let bytes = axum::body::to_bytes(response.into_body(), 64)
        .await
        .unwrap();
    assert_eq!(bytes.as_ref(), "日本語".as_bytes());

    // Deleting the document for good: a viewer, a stranger and another
    // collection's address are refused; the owner's delete frees its bytes,
    // after which the file is gone, and asking again answers the same.
    let purge = |scope: CollectionId, token: &str| {
        Request::builder()
            .method("POST")
            .uri(format!("/api/v1/collections/{scope}/assets/{doc}/purge"))
            .header("authorization", format!("Bearer {token}"))
            .header("origin", "https://collector.example")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"expected_revision":1}"#))
            .unwrap()
    };
    for (scope, token, expected) in [
        (collection.id, &viewer_token, StatusCode::FORBIDDEN),
        (collection.id, &stranger_token, StatusCode::NOT_FOUND),
        (other_collection.id, &owner_token, StatusCode::NOT_FOUND),
    ] {
        let response = app.clone().oneshot(purge(scope, token)).await.unwrap();
        assert_eq!(response.status(), expected);
    }
    let mut freed = Vec::new();
    for _ in 0..2 {
        let response = app
            .clone()
            .oneshot(purge(collection.id, &owner_token))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        let result: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        freed.push(result["freed_bytes"].as_u64().unwrap());
    }
    assert!(freed[0] >= "日本語 <b>plain text</b>".len() as u64);
    assert_eq!(freed[0], freed[1]);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/collections/{}/assets/{doc}/original",
                    collection.id
                ))
                .header("authorization", format!("Bearer {owner_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    // A document hidden with the older archive action is listed for curators
    // only, and can then be deleted for good like any other.
    let send = |method: &str, uri: String, token: &str, key: &str, body: Body| {
        Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {token}"))
            .header("origin", "https://collector.example")
            .header("idempotency-key", key)
            .header("content-type", "application/json")
            .body(body)
            .unwrap()
    };
    let response = app
        .clone()
        .oneshot(send(
            "POST",
            format!(
                "/api/v1/collections/{}/assets?subject_kind=item&subject_id={}&kind=document&visibility=shared",
                collection.id, item.id
            ),
            &owner_token,
            "http-hidden-document",
            Body::from("hidden earlier"),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let hidden: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let hidden = hidden["id"].as_str().unwrap().to_owned();
    let response = app
        .clone()
        .oneshot(send(
            "POST",
            format!(
                "/api/v1/collections/{}/assets/{hidden}/archive?expected_revision=1",
                collection.id
            ),
            &owner_token,
            "http-hide-document",
            Body::empty(),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let list = |token: &str| {
        Request::builder()
            .uri(format!("/api/v1/items/{}/hidden-attachments", item.id))
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap()
    };
    let response = app.clone().oneshot(list(&viewer_token)).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = app.clone().oneshot(list(&owner_token)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let listed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let listed = listed.as_array().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["asset"]["id"], hidden.as_str());
    assert_eq!(listed[0]["asset"]["archived"], true);
    let frees = listed[0]["frees_bytes"].as_u64().unwrap();
    assert!(frees >= "hidden earlier".len() as u64);
    let response = app
        .clone()
        .oneshot(send(
            "POST",
            format!(
                "/api/v1/collections/{}/assets/{hidden}/purge",
                collection.id
            ),
            &owner_token,
            "http-purge-hidden",
            Body::from(r#"{"expected_revision":2}"#),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 1024)
        .await
        .unwrap();
    let result: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        result["freed_bytes"].as_u64().unwrap(),
        frees,
        "the list promised a different size than the delete freed"
    );
    let response = app.clone().oneshot(list(&owner_token)).await.unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
        serde_json::json!([])
    );

    // A cover hidden the same way is listed with the covers, not with the
    // photos, scans and documents.
    let response = app
        .clone()
        .oneshot(send(
            "POST",
            format!(
                "/api/v1/collections/{}/assets?subject_kind=item&subject_id={}&kind=cover&visibility=shared",
                collection.id, item.id
            ),
            &owner_token,
            "http-hidden-cover",
            Body::from(png.to_vec()),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let cover: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let cover = cover["id"].as_str().unwrap().to_owned();
    let response = app
        .clone()
        .oneshot(send(
            "POST",
            format!(
                "/api/v1/collections/{}/assets/{cover}/archive?expected_revision=1",
                collection.id
            ),
            &owner_token,
            "http-hide-cover",
            Body::empty(),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let covers = |token: &str| {
        Request::builder()
            .uri(format!("/api/v1/items/{}/hidden-covers", item.id))
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap()
    };
    let response = app.clone().oneshot(covers(&viewer_token)).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = app.clone().oneshot(covers(&owner_token)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let listed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let listed = listed.as_array().unwrap();
    // Covers hidden earlier in this test are listed too; every one is a
    // hidden cover.
    assert!(
        listed
            .iter()
            .any(|row| row["asset"]["id"] == cover.as_str())
    );
    assert!(
        listed
            .iter()
            .all(|row| row["asset"]["kind"] == "cover" && row["asset"]["archived"] == true)
    );
    let response = app.clone().oneshot(list(&owner_token)).await.unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
        serde_json::json!([]),
        "a hidden cover was listed with the attachments"
    );
    // Curators can see a hidden cover's thumbnail before deleting it; its
    // original stays hidden, and a viewer sees nothing.
    let read = |file: &str, token: &str| {
        Request::builder()
            .uri(format!(
                "/api/v1/collections/{}/assets/{cover}/{file}",
                collection.id
            ))
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap()
    };
    let response = app
        .clone()
        .oneshot(read("thumbnail", &owner_token))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let response = app
        .clone()
        .oneshot(read("original", &owner_token))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let response = app
        .clone()
        .oneshot(read("thumbnail", &viewer_token))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn bounded_item_command_accepts_editable_fields_and_rejects_owned_state() {
    let (_root, mut state) = state();
    state.ingress = Ingress::Private;
    let owner = state
        .store
        .create_user("command-owner", "a long owner password", true)
        .unwrap();
    let actor = Principal {
        user_id: owner,
        administrator: true,
        device_id: None,
    };
    let collection = state
        .service
        .create_collection(
            &test_authentication(&actor),
            typed_collection("Commands"),
            &command(),
        )
        .unwrap();
    let (token, _) = state.store.issue_session(owner, "browser").unwrap();
    let id = ItemId::new();
    let command = serde_json::json!({
        "collection_id": collection.id,
        "title": "Bounded command",
        "subtitle": "Editable",
        "domain": {
            "module": "org.junk.music",
            "schema_version": 1,
            "payload": {"preserved":true}
        },
        "identity": "unidentified",
        "translations": [],
        "identifiers": [],
        "wishlist": false
    });
    let app = router(state);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/items/{id}"))
                .header("origin", "https://collector.example")
                .header("authorization", format!("Bearer {token}"))
                .header("idempotency-key", "bounded-item-create")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&serde_json::json!({
                        "command": command,
                        "expected_revision": 0
                    }))
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let response_body = axum::body::to_bytes(response.into_body(), 8192)
        .await
        .unwrap();
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&response_body)
    );

    for forbidden_field in [
        "specimens",
        "captures",
        "assets",
        "evidence",
        "representations",
        "legacy_payload_locator",
        "metadata",
        "revision",
        "updated_at",
    ] {
        let mut injected = command.clone();
        injected
            .as_object_mut()
            .unwrap()
            .insert(forbidden_field.into(), serde_json::json!([]));
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri(format!("/api/v1/items/{id}"))
                    .header("origin", "https://collector.example")
                    .header("authorization", format!("Bearer {token}"))
                    .header(
                        "idempotency-key",
                        format!("forbidden-field-{forbidden_field}"),
                    )
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "command": injected,
                            "expected_revision": 1
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "server-owned field {forbidden_field} was accepted"
        );
    }
}

#[tokio::test]
async fn focused_inventory_routes_require_curator_role_and_revisioned_idempotent_commands() {
    let (_root, mut state) = state();
    state.ingress = Ingress::Private;
    let owner = state
        .store
        .create_user("inventory-owner", "a long owner password", true)
        .unwrap();
    let viewer = state
        .store
        .create_user("inventory-viewer", "a long viewer password", false)
        .unwrap();
    let actor = Principal {
        user_id: owner,
        administrator: true,
        device_id: None,
    };
    let collection = state
        .service
        .create_collection(
            &test_authentication(&actor),
            typed_collection("Inventory"),
            &command(),
        )
        .unwrap();
    state
        .store
        .grant(collection.id, viewer, Role::Viewer)
        .unwrap();
    let stored = Item {
        purchase_orders: vec![],
        lifecycle: Default::default(),
        id: ItemId::new(),
        collection_id: collection.id,
        revision: Revision(0),
        title: "Lifecycle".into(),
        subtitle: String::new(),
        domain: ModuleData {
            module: ModuleId("org.junk.music".into()),
            schema_version: 1,
            payload: RawJson::from_value(serde_json::json!({})),
        },
        identity: IdentityState::Unidentified,
        translations: vec![],
        identifiers: vec![],
        specimens: vec![],
        wishlist: true,
        captures: vec![],
        assets: vec![],
        metadata: MetadataState::default(),
        deleted: false,
        updated_at: chrono::Utc::now(),
    };
    let saved = state
        .service
        .save_item(&actor, stored.id, stored.into(), Revision(0), &command())
        .unwrap();
    let (owner_token, _) = state.store.issue_session(owner, "owner browser").unwrap();
    let (viewer_token, _) = state.store.issue_session(viewer, "viewer browser").unwrap();
    let app = router(state);
    let body = serde_json::to_vec(&serde_json::json!({
        "expected_revision": saved.revision,
        "details": {
            "label": "Owned copy",
            "condition": "good",
            "ownership": "owned",
            "possession": "present",
            "acquisition": null,
            "private_notes": "private"
        }
    }))
    .unwrap();

    let denied = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/items/{}/specimens", saved.id))
                .header("origin", "https://collector.example")
                .header("authorization", format!("Bearer {viewer_token}"))
                .header("idempotency-key", "viewer-cannot-create-specimen")
                .header("content-type", "application/json")
                .body(Body::from(body.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);

    let missing_key = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/items/{}/specimens", saved.id))
                .header("origin", "https://collector.example")
                .header("authorization", format!("Bearer {owner_token}"))
                .header("origin", "https://collector.example")
                .header("content-type", "application/json")
                .body(Body::from(body.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_key.status(), StatusCode::BAD_REQUEST);

    for _ in 0..2 {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/v1/items/{}/specimens", saved.id))
                    .header("origin", "https://collector.example")
                    .header("authorization", format!("Bearer {owner_token}"))
                    .header("idempotency-key", "create-owned-specimen")
                    .header("content-type", "application/json")
                    .body(Body::from(body.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 32 * 1024)
            .await
            .unwrap();
        assert_eq!(
            status,
            StatusCode::OK,
            "{}",
            String::from_utf8_lossy(&bytes)
        );
        let item: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(item["specimens"].as_array().unwrap().len(), 1);
        assert_eq!(item["specimens"][0]["private_notes"], "private");
    }
}

#[tokio::test]
async fn mutation_requires_key_and_http_replay_has_stable_conflict_code() {
    let (_root, mut state) = state();
    state.ingress = Ingress::Private;
    let owner = state
        .store
        .create_user("idempotency-owner", "a long owner password", true)
        .unwrap();
    let actor = Principal {
        user_id: owner,
        administrator: true,
        device_id: None,
    };
    let collection = state
        .service
        .create_collection(
            &test_authentication(&actor),
            typed_collection("Idempotency"),
            &command(),
        )
        .unwrap();
    let (token, _) = state.store.issue_session(owner, "browser").unwrap();
    let id = ItemId::new();
    let command = serde_json::json!({
        "collection_id": collection.id,
        "title": "One effect",
        "subtitle": "",
                "domain": {"module":"org.junk.music","schema_version":1,"payload":{}},
        "identity": "unidentified",
        "translations": [],
        "identifiers": [],
        "wishlist": false
    });
    let body = serde_json::to_vec(&serde_json::json!({
        "command": command,
        "expected_revision": 0
    }))
    .unwrap();
    let app = router(state);

    let missing = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/items/{id}"))
                .header("origin", "https://collector.example")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(body.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::BAD_REQUEST);

    for _ in 0..2 {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri(format!("/api/v1/items/{id}"))
                    .header("origin", "https://collector.example")
                    .header("authorization", format!("Bearer {token}"))
                    .header("idempotency-key", "http-retry-key")
                    .header("content-type", "application/json")
                    .body(Body::from(body.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    let mut changed = command;
    changed["title"] = serde_json::json!("Changed payload");
    let conflict = app
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/items/{id}"))
                .header("origin", "https://collector.example")
                .header("authorization", format!("Bearer {token}"))
                .header("idempotency-key", "http-retry-key")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&serde_json::json!({
                        "command": changed,
                        "expected_revision": 0
                    }))
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    let body = axum::body::to_bytes(conflict.into_body(), 8192)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap()["error"]["code"],
        "idempotency_conflict"
    );
}

#[tokio::test]
async fn full_item_envelope_preserves_server_owned_state_and_rejects_changes() {
    let (_root, mut state) = state();
    state.ingress = Ingress::Private;
    let owner = state
        .store
        .create_user("legacy-owner", "a long owner password", true)
        .unwrap();
    let actor = Principal {
        user_id: owner,
        administrator: true,
        device_id: None,
    };
    let collection = state
        .service
        .create_collection(
            &test_authentication(&actor),
            typed_collection("Legacy client"),
            &command(),
        )
        .unwrap();
    let stored = Item {
        purchase_orders: vec![],
        lifecycle: Default::default(),
        id: ItemId::new(),
        collection_id: collection.id,
        revision: Revision(0),
        title: "Before".into(),
        subtitle: String::new(),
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
        updated_at: chrono::Utc::now(),
    };
    let saved = state
        .service
        .save_item(&actor, stored.id, stored.into(), Revision(0), &command())
        .unwrap();
    let mut legacy = Catalog::item(&*state.store, saved.id).unwrap();
    legacy.title = "Updated through full item envelope".into();
    let store = state.store.clone();
    let (token, _) = store.issue_session(owner, "browser").unwrap();
    let app = router(state);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/items/{}", saved.id))
                .header("origin", "https://collector.example")
                .header("authorization", format!("Bearer {token}"))
                .header("idempotency-key", "full-item-update")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&serde_json::json!({
                        "item": legacy,
                        "expected_revision": saved.revision
                    }))
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        Catalog::item(&*store, saved.id).unwrap().title,
        "Updated through full item envelope"
    );

    let mut tampered = Catalog::item(&*store, saved.id).unwrap();
    tampered.deleted = true;
    let response = app
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/items/{}", saved.id))
                .header("origin", "https://collector.example")
                .header("authorization", format!("Bearer {token}"))
                .header("idempotency-key", "full-item-owned-field-change")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&serde_json::json!({
                        "item": tampered,
                        "expected_revision": Revision(2)
                    }))
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(!Catalog::item(&*store, saved.id).unwrap().deleted);
}

#[tokio::test]
async fn static_modules_load_for_wrong_origin_guidance_but_api_stays_protected() {
    let (_root, state) = state();
    let app = router(state);
    for (path, status) in [
        ("/app.js", StatusCode::OK),
        ("/api/v1/features", StatusCode::FORBIDDEN),
        ("/administration.js", StatusCode::NOT_FOUND),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header("origin", "http://127.0.0.1:9842")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), status, "{path}");
    }
}

#[tokio::test]
async fn metadata_review_routes_are_curation_only_and_effective_display_is_viewer_safe() {
    let (_root, mut state) = state();
    state.ingress = Ingress::Private;
    let owner = state
        .store
        .create_user("metadata-http-owner", "a long owner password", true)
        .unwrap();
    let viewer = state
        .store
        .create_user("metadata-http-viewer", "a long viewer password", false)
        .unwrap();
    let owner_actor = Principal {
        user_id: owner,
        administrator: true,
        device_id: None,
    };
    let collection = state
        .service
        .create_collection(
            &test_authentication(&owner_actor),
            typed_collection("Metadata HTTP"),
            &command(),
        )
        .unwrap();
    state
        .store
        .grant(collection.id, viewer, Role::Viewer)
        .unwrap();
    let item_id = ItemId::new();
    let saved = state
        .service
        .save_item(
            &owner_actor,
            item_id,
            collector_app::SaveItemCommand {
                collection_id: collection.id,
                title: "Inventory title".into(),
                subtitle: "Inventory edition".into(),
                domain: ModuleData {
                    module: ModuleId("org.junk.music".into()),
                    schema_version: 1,
                    payload: RawJson::from_value(serde_json::json!({})),
                },
                identity: IdentityState::Tentative,
                translations: vec![],
                identifiers: vec![],
                wishlist: false,
            },
            Revision(0),
            &command(),
        )
        .unwrap();
    let png = [
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 4,
        0, 0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 100, 248, 15, 0, 1, 5,
        1, 1, 39, 24, 227, 102, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    let artwork = state
        .service
        .create_asset(
            &owner_actor,
            collector_app::CreateAssetCommand {
                collection_id: collection.id,
                subject: AssetSubject::Item { item_id },
                kind: AssetKind::Cover,
                visibility: Visibility::Shared,
                alt_text: "Effective cover".into(),
            },
            &png,
            &command(),
        )
        .unwrap();
    let candidate = MetadataCandidateObservation {
        identity: MetadataCandidateIdentity {
            provider: ModuleId("org.junk.providers.musicbrainz".into()),
            provider_record_id: "11111111-1111-1111-1111-111111111111".into(),
            provider_record_version: Some("fixture-v1".into()),
        },
        title: MetadataText {
            value: "Effective album".into(),
            language: Some(LanguageTag::new("ja").unwrap()),
        },
        subtitle: Some(MetadataText {
            value: "Fixture artist".into(),
            language: Some(LanguageTag::new("ja").unwrap()),
        }),
        artwork: Some(artwork.id),
        complete_identity: false,
        strength: MatchStrength::Name,
        provider_priority: 20,
        observation: RawJson::from_value(serde_json::json!({
            "private_raw_marker": "must-not-reach-the-client",
            "unreviewed_url": "javascript:alert(1)",
            "raw_html": "<script>bad()</script>"
        })),
    };
    state
        .service
        .refresh_metadata(
            &owner_actor,
            saved.id,
            collector_app::RefreshMetadataCommand {
                source_import: None,
                expected_revision: Revision(0),
                observation: MetadataRefreshObservation {
                    id: ObservationId::new(),
                    outcome: MetadataRefreshOutcome::Candidates,
                    candidates: vec![candidate],
                    raw_observation: RawJson::from_value(serde_json::json!({
                        "provider_secret": "must-not-reach-the-client"
                    })),
                    observed_at: chrono::Utc::now(),
                },
            },
            &command(),
        )
        .unwrap();
    for (revision, field) in [
        (Revision(1), MetadataField::Title),
        (Revision(2), MetadataField::Subtitle),
    ] {
        state
            .service
            .update_metadata_authority(
                &owner_actor,
                saved.id,
                collector_app::UpdateMetadataAuthorityCommand {
                    expected_revision: revision,
                    change: collector_app::MetadataAuthorityChange::ClearFieldOverride { field },
                },
                &command(),
            )
            .unwrap();
    }
    let (owner_token, _) = state.store.issue_session(owner, "browser").unwrap();
    let (viewer_token, _) = state.store.issue_session(viewer, "browser").unwrap();
    let app = router(state.clone());

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/items/{item_id}/metadata"))
                .header("authorization", format!("Bearer {viewer_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/items/{item_id}/metadata"))
                .header("authorization", format!("Bearer {owner_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 128 * 1024)
        .await
        .unwrap();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(!text.contains("private_raw_marker"));
    assert!(!text.contains("provider_secret"));
    assert!(!text.contains("javascript:"));
    assert!(!text.contains("<script>"));
    let review: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    // A name-only suggestion remains available for explicit selection.
    assert_eq!(review["display"]["title"]["value"], "Inventory title");
    assert_eq!(review["display"]["resolution"], "tentative");
    assert_eq!(review["candidates"][0]["current"], true);
    assert_eq!(review["candidates"][0]["title"]["language"], "ja");
    assert_eq!(review["permissions"]["can_update"], true);
    assert_eq!(review["providers"][0]["availability"], "unconfigured");

    let select = serde_json::json!({
        "expected_revision": 2,
        "change": {
            "change": "select_candidate",
            "candidate": {
                "provider": "org.junk.providers.musicbrainz",
                "provider_record_id": "11111111-1111-1111-1111-111111111111",
                "provider_record_version": "fixture-v1"
            }
        }
    });
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/items/{item_id}/metadata"))
                .header("authorization", format!("Bearer {owner_token}"))
                .header("origin", "https://collector.example")
                .header("content-type", "application/json")
                .header("idempotency-key", "metadata-stale-selection")
                .body(Body::from(select.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);

    let mut select = select;
    select["expected_revision"] = serde_json::json!(3);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/items/{item_id}/metadata"))
                .header("authorization", format!("Bearer {owner_token}"))
                .header("origin", "https://collector.example")
                .header("content-type", "application/json")
                .header("idempotency-key", "metadata-current-selection")
                .body(Body::from(select.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let selected: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), 128 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(status, StatusCode::OK, "{selected}");
    assert_eq!(selected["display"]["resolution"], "selected");
    assert_eq!(selected["candidates"][0]["selected"], true);

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/items/{item_id}"))
                .header("authorization", format!("Bearer {viewer_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 128 * 1024)
        .await
        .unwrap();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(!text.contains("must-not-reach-the-client"));
    let presented: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        presented["effective_metadata"]["title"]["value"],
        "Effective album"
    );
    assert_eq!(
        presented["effective_metadata"]["artwork"],
        artwork.id.to_string()
    );
    assert_eq!(presented["primary_artwork"], artwork.id.to_string());
    assert_eq!(presented["title"], "Effective album");
    assert!(presented.get("inventory_title").is_none());
    assert!(presented.get("inventory_subtitle").is_none());
    assert!(presented.get("metadata").is_none());

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/items?collection_id={}&search=Effective%20album",
                    collection.id
                ))
                .header("authorization", format!("Bearer {viewer_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 128 * 1024)
        .await
        .unwrap();
    let page: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(page["items"][0]["id"], item_id.to_string());

    // Search must use the same authority/updated inventory policy as display,
    // including unrelated edits and rebuilding from the archive.
    for correction in [false, true] {
        let mut changed = state.store.item(item_id).unwrap();
        changed.wishlist = !changed.wishlist;
        if correction {
            changed.title = "Corrected inventory".into();
        }
        let revision = changed.revision;
        state
            .service
            .save_item(
                &owner_actor,
                item_id,
                collector_app::SaveItemCommand {
                    collection_id: changed.collection_id,
                    title: changed.title,
                    subtitle: changed.subtitle,
                    domain: changed.domain,
                    identity: changed.identity,
                    translations: changed.translations,
                    identifiers: changed.identifiers,
                    wishlist: changed.wishlist,
                },
                revision,
                &command(),
            )
            .unwrap();
        for rebuild in [false, true] {
            if rebuild {
                collector_app::AdministrationPort::reindex(state.store.as_ref()).unwrap();
            }
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!(
                            "/api/v1/items?collection_id={}&search={}",
                            collection.id,
                            if correction {
                                "Corrected"
                            } else {
                                "Effective%20album"
                            }
                        ))
                        .header("authorization", format!("Bearer {viewer_token}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let page: serde_json::Value = serde_json::from_slice(
                &axum::body::to_bytes(response.into_body(), 128 * 1024)
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(
                page["items"][0]["title"],
                if correction {
                    "Corrected inventory"
                } else {
                    "Effective album"
                }
            );
        }
    }

    let completion_body = serde_json::json!({"job_id": JobId::new(), "expected_revision": 0});
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/v1/items/{item_id}/metadata/acquisitions/complete"
                ))
                .header("authorization", format!("Bearer {viewer_token}"))
                .header("origin", "https://collector.example")
                .header("content-type", "application/json")
                .header("idempotency-key", "viewer-completion-denied")
                .body(Body::from(completion_body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    state.exposure.public_curation = false;
    state.ingress = Ingress::Public;
    let public = router(state);
    let response = public
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/items/{item_id}/metadata"))
                .header("authorization", format!("Bearer {owner_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let response = public
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/v1/items/{item_id}/metadata/acquisitions/complete"
                ))
                .header("authorization", format!("Bearer {owner_token}"))
                .header("origin", "https://collector.example")
                .header("content-type", "application/json")
                .header("idempotency-key", "public-completion-absent")
                .body(Body::from(completion_body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn browser_command_account_precondition_cannot_switch_or_supply_authority() {
    let (_root, state) = state();
    let user = state
        .store
        .create_user("owner", "a sufficiently long password", true)
        .unwrap();
    let (token, authenticated) = state.store.issue_session(user, "browser").unwrap();
    let app = router(state);
    for (expected, status) in [
        (user.to_string(), StatusCode::OK),
        (UserId::new().to_string(), StatusCode::UNAUTHORIZED),
        ("malformed".into(), StatusCode::UNAUTHORIZED),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/me")
                    .header("cookie", format!("collector_session={token}"))
                    .header("x-collector-actor", expected)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), status);
    }
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/me")
                .header("x-collector-actor", user.to_string())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!(
                    "/api/v1/devices/{}",
                    authenticated.principal.device_id.unwrap()
                ))
                .header("cookie", format!("collector_session={token}"))
                .header("origin", "https://collector.example")
                .header("idempotency-key", "wrong-account-action")
                .header("x-collector-actor", UserId::new().to_string())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/me")
                .header("cookie", format!("collector_session={token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "mismatched command revoked the session"
    );
}

#[tokio::test]
async fn entry_and_settings_pages_load_on_every_listener_with_or_without_trailing_slash() {
    let (_root, mut state) = state();
    for ingress in [Ingress::Public, Ingress::Private] {
        state.ingress = ingress;
        let app = router(state.clone());
        for path in [
            format!("/entry/{}", ItemId::new()),
            format!("/entry/{}/files", ItemId::new()),
            "/settings".to_string(),
            "/settings/profile".to_string(),
            "/settings/music/import-defaults".to_string(),
            "/settings/".to_string(),
            "/lists/".to_string(),
            "/entry".to_string(),
            "/entry/".to_string(),
        ] {
            let response = app
                .clone()
                .oneshot(Request::builder().uri(&path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            assert!(
                String::from_utf8_lossy(&body).contains("/app.js"),
                "{path} did not serve the app"
            );
        }
    }
}

#[tokio::test]
async fn collection_lists_reads_and_writes_follow_listener_composition_and_roles() {
    use collector_app::CreateCollectionList;
    let (_root, mut state) = state();
    let user = state
        .store
        .create_user("list-owner", "a long test password", true)
        .unwrap();
    let actor = Principal {
        user_id: user,
        administrator: true,
        device_id: None,
    };
    let collection = state
        .service
        .create_collection(
            &test_authentication(&actor),
            typed_collection("Lists"),
            &command(),
        )
        .unwrap();
    let list = state
        .service
        .create_collection_list(
            &actor,
            collection.id,
            CreateCollectionList {
                kind: None,
                name: "Playlist".into(),
            },
            &command(),
        )
        .unwrap();
    let (token, _) = state.store.issue_session(user, "browser").unwrap();
    let url = format!("/api/v1/collections/{}/lists", collection.id);
    let app = router(state.clone());
    for path in [
        "/lists".to_string(),
        url.clone(),
        format!("{url}/{}", list.id),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }
    let hidden = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(&url)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .header("origin", "https://collector.example")
                .header("idempotency-key", "public-list")
                .body(Body::from(r#"{"name":"Hidden"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(hidden.status(), StatusCode::METHOD_NOT_ALLOWED);
    state.ingress = Ingress::Private;
    let viewer = state
        .store
        .create_user("list-viewer", "another long password", false)
        .unwrap();
    Catalog::grant(state.store.as_ref(), collection.id, viewer, Role::Viewer).unwrap();
    let (viewer_token, _) = state.store.issue_session(viewer, "browser").unwrap();
    let app = router(state.clone());
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(&url)
                .header("authorization", format!("Bearer {viewer_token}"))
                .header("content-type", "application/json")
                .header("origin", "https://collector.example")
                .header("idempotency-key", "viewer-list")
                .body(Body::from(r#"{"name":"Forbidden"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = app
        .oneshot(
            Request::builder()
                .uri(format!("{url}/{}", list.id))
                .header("authorization", format!("Bearer {viewer_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["list"]["can_edit"], false);
}

#[tokio::test]
async fn dat_upload_is_administration_only_and_binds_exact_bytes_and_metadata() {
    let (root, mut state) = state();
    let owner = state
        .store
        .create_user("dat-admin", "a long test password", true)
        .unwrap();
    let viewer = state
        .store
        .create_user("dat-viewer", "a long viewer password", false)
        .unwrap();
    let actor = Principal {
        user_id: owner,
        administrator: true,
        device_id: None,
    };
    let collection = state
        .service
        .create_collection(
            &test_authentication(&actor),
            CreateCollectionCommand {
                name: "Game DATs".into(),
                module: ModuleId("org.junk.games".into()),
            },
            &command(),
        )
        .unwrap();
    Catalog::grant(&*state.store, collection.id, viewer, Role::Viewer).unwrap();
    let (token, _) = state.store.issue_session(owner, "dat-upload").unwrap();
    let (viewer_token, _) = state.store.issue_session(viewer, "dat-upload").unwrap();
    let uri = format!(
        "/api/v1/admin/collections/{}/catalog-upload?system=nes&catalog=fixture&byte_domain=org.junk.game.raw-bytes",
        collection.id
    );
    let request = |token: Option<&str>, key: &str, bytes: Vec<u8>| {
        let mut builder = Request::builder()
            .method("POST")
            .uri(&uri)
            .header("origin", "https://collector.example")
            .header("content-type", "application/octet-stream")
            .header("idempotency-key", key);
        if let Some(token) = token {
            builder = builder.header("authorization", format!("Bearer {token}"));
        }
        builder.body(Body::from(bytes)).unwrap()
    };
    assert_eq!(
        router(state.clone())
            .oneshot(request(Some(&token), "hidden", b"data".to_vec()))
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    state.ingress = Ingress::Private;
    let app = router(state.clone());
    assert_eq!(
        app.clone()
            .oneshot(request(None, "anonymous", b"data".to_vec()))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        app.clone()
            .oneshot(request(Some(&viewer_token), "viewer", b"data".to_vec()))
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert!(!root.path().join("state/catalog-uploads").exists());
    assert_eq!(
        app.clone()
            .oneshot(request(Some(&token), "empty", vec![]))
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        app.clone()
            .oneshot(request(Some(&token), "zip", b"PK\x03\x04archive".to_vec()))
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        app.clone()
            .oneshot(request(
                Some(&token),
                "too-large",
                vec![0; collector_app::MAX_DAT_UPLOAD_BYTES + 1]
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    let first = app
        .clone()
        .oneshot(request(Some(&token), "exact-upload", b"data".to_vec()))
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::ACCEPTED);
    let first = axum::body::to_bytes(first.into_body(), 4096).await.unwrap();
    let replay = app
        .clone()
        .oneshot(request(Some(&token), "exact-upload", b"data".to_vec()))
        .await
        .unwrap();
    assert_eq!(replay.status(), StatusCode::ACCEPTED);
    assert_eq!(
        first,
        axum::body::to_bytes(replay.into_body(), 4096)
            .await
            .unwrap()
    );
    assert_eq!(
        app.clone()
            .oneshot(request(Some(&token), "exact-upload", b"diff".to_vec()))
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let changed_platform = Request::builder()
        .method("POST")
        .uri(uri.replace("system=nes", "system=snes"))
        .header("origin", "https://collector.example")
        .header("authorization", format!("Bearer {token}"))
        .header("idempotency-key", "exact-upload")
        .body(Body::from("data"))
        .unwrap();
    assert_eq!(
        app.oneshot(changed_platform).await.unwrap().status(),
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn collection_rename_and_delete_follow_roles_listener_and_confirmation() {
    let (_root, mut state) = state();
    state.ingress = Ingress::Private;
    let owner = state
        .store
        .create_user("shelf-owner", "a long test password", true)
        .unwrap();
    let curator = state
        .store
        .create_user("shelf-curator", "a long test password", false)
        .unwrap();
    let admin = state
        .store
        .create_user("other-admin", "a long test password", true)
        .unwrap();
    let token = |user| state.store.issue_session(user, "browser").unwrap().0;
    let (owner_token, curator_token, admin_token) = (token(owner), token(curator), token(admin));
    async fn call(
        app: &axum::Router,
        method: &str,
        uri: &str,
        token: &str,
        key: Option<&str>,
        body: serde_json::Value,
    ) -> (StatusCode, serde_json::Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {token}"))
            .header("origin", "https://collector.example")
            .header("content-type", "application/json");
        if let Some(key) = key {
            request = request.header("idempotency-key", key);
        }
        let body = if method == "GET" {
            Body::empty()
        } else {
            Body::from(body.to_string())
        };
        let response = app
            .clone()
            .oneshot(request.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
        )
    }
    let app = router(state.clone());
    let null = serde_json::Value::Null;

    // Creating a collection answers with what the page needs to open it.
    let (status, created) = call(
        &app,
        "POST",
        "/api/v1/admin/collections",
        &owner_token,
        Some("create-shelf"),
        serde_json::json!({"name": "Shelf", "module": "org.junk.music"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(created["name"], "Shelf");
    let id = created["id"].as_str().unwrap().to_owned();
    Catalog::grant(
        state.store.as_ref(),
        id.parse().unwrap(),
        curator,
        Role::Curator,
    )
    .unwrap();

    let (status, listed) = call(
        &app,
        "GET",
        "/api/v1/managed-collections",
        &owner_token,
        None,
        null.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let shelf = &listed["collections"][0];
    assert_eq!(
        (shelf["name"].as_str(), shelf["entry_count"].as_u64()),
        (Some("Shelf"), Some(0))
    );
    assert_eq!(shelf["member_count"], 2);
    assert_eq!(shelf["can_delete"], true);
    let revision = shelf["revision"].clone();
    let (_, listed) = call(
        &app,
        "GET",
        "/api/v1/managed-collections",
        &curator_token,
        None,
        null.clone(),
    )
    .await;
    // A curator sees the collection, and why they can't manage it.
    let seen = &listed["collections"][0];
    assert_eq!(
        (seen["can_rename"].as_bool(), seen["can_delete"].as_bool()),
        (Some(false), Some(false))
    );
    assert!(
        seen["delete_unavailable"]
            .as_str()
            .unwrap()
            .contains("Owner")
    );
    assert_eq!(seen.get("member_count"), None);

    // The delete confirmation shows what goes and what is still running.
    let deletion = format!("/api/v1/collections/{id}/deletion");
    let (status, preview) = call(&app, "GET", &deletion, &owner_token, None, null.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (preview["name"].as_str(), preview["entry_count"].as_u64()),
        (Some("Shelf"), Some(0))
    );
    assert_eq!(preview["blockers"].as_array().unwrap().len(), 0);
    assert_eq!(
        call(&app, "GET", &deletion, &curator_token, None, null.clone())
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    // Work that is already gone: the refreshed confirmation, with a note.
    let (status, refreshed) = call(
        &app,
        "POST",
        &format!("/api/v1/collections/{id}/work/cancel"),
        &owner_token,
        Some("cancel-nothing"),
        serde_json::json!({"kind": "task", "id": JobId::new().to_string()}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(refreshed["notice"].is_string());
    assert_eq!(refreshed["blockers"].as_array().unwrap().len(), 0);

    let rename = format!("/api/v1/collections/{id}/name");
    let body = serde_json::json!({"expected_revision": revision, "name": "Records"});
    assert_eq!(
        call(&app, "PUT", &rename, &owner_token, None, body.clone())
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(
            &app,
            "PUT",
            &rename,
            &curator_token,
            Some("curator-rename"),
            body.clone()
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (status, renamed) = call(
        &app,
        "PUT",
        &rename,
        &owner_token,
        Some("rename"),
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (renamed["id"].as_str(), renamed["name"].as_str()),
        (Some(id.as_str()), Some("Records"))
    );

    // An administrator without a role may act only where administration is
    // reachable on the listener.
    let mut public = state.clone();
    public.ingress = Ingress::Public;
    public.exposure = Exposure {
        public_curation: true,
        public_administration: false,
    };
    let public_app = router(public);
    let body = serde_json::json!({"expected_revision": renamed["revision"], "name": "Vinyl"});
    assert_eq!(
        call(
            &public_app,
            "PUT",
            &rename,
            &admin_token,
            Some("admin-public"),
            body.clone()
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (_, listed) = call(
        &public_app,
        "GET",
        "/api/v1/managed-collections",
        &admin_token,
        None,
        null.clone(),
    )
    .await;
    assert_eq!(listed["collections"].as_array().unwrap().len(), 0);
    let (status, renamed) = call(
        &app,
        "PUT",
        &rename,
        &admin_token,
        Some("admin-private"),
        body,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(renamed["your_role"], null);

    // Deletion repeats the name and entry count the person was shown.
    let delete = format!("/api/v1/collections/{id}/delete");
    for (confirmation, expected, code) in [
        (
            serde_json::json!({"confirm_name": "vinyl", "confirm_entry_count": 0}),
            StatusCode::BAD_REQUEST,
            "invalid_request",
        ),
        (
            serde_json::json!({"confirm_name": "Vinyl", "confirm_entry_count": 3}),
            StatusCode::CONFLICT,
            "revision_conflict",
        ),
    ] {
        let (status, error) = call(&app, "POST", &delete, &owner_token, None, confirmation).await;
        assert_eq!(status, expected);
        assert_eq!(error["error"]["code"], code);
    }
    let confirmation = serde_json::json!({"confirm_name": "Vinyl", "confirm_entry_count": 0});
    assert_eq!(
        call(
            &app,
            "POST",
            &delete,
            &curator_token,
            None,
            confirmation.clone()
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (status, deleted) = call(
        &app,
        "POST",
        &delete,
        &owner_token,
        None,
        confirmation.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (
            deleted["name"].as_str(),
            deleted["deleted_entries"].as_u64()
        ),
        (Some("Vinyl"), Some(0))
    );
    // The web client resends once after a network error: the same answer
    // for people who could delete it, nothing for anyone else.
    for token in [&owner_token, &admin_token] {
        let (status, again) = call(&app, "POST", &delete, token, None, confirmation.clone()).await;
        assert_eq!(
            (status, again["collection_id"].as_str()),
            (StatusCode::OK, Some(id.as_str()))
        );
    }
    assert_eq!(
        call(
            &app,
            "POST",
            &delete,
            &curator_token,
            None,
            confirmation.clone()
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (_, listed) = call(
        &app,
        "GET",
        "/api/v1/managed-collections",
        &owner_token,
        None,
        null.clone(),
    )
    .await;
    assert_eq!(listed["collections"].as_array().unwrap().len(), 0);
    assert_eq!(
        call(
            &app,
            "GET",
            &format!("/api/v1/collections/{id}"),
            &owner_token,
            None,
            null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn review_routes_return_the_types_reasons_with_words_and_ways_out() {
    let (_root, mut state) = state();
    state.ingress = Ingress::Private;
    let owner = state
        .store
        .create_user("review-http-owner", "a long owner password", true)
        .unwrap();
    let viewer = state
        .store
        .create_user("review-http-viewer", "a long viewer password", false)
        .unwrap();
    let actor = Principal {
        user_id: owner,
        administrator: true,
        device_id: None,
    };
    let music = state
        .service
        .create_collection(
            &test_authentication(&actor),
            typed_collection("Review music"),
            &command(),
        )
        .unwrap();
    let games = state
        .service
        .create_collection(
            &test_authentication(&actor),
            CreateCollectionCommand {
                name: "Review games".into(),
                module: ModuleId("org.junk.games".into()),
            },
            &command(),
        )
        .unwrap();
    state.store.grant(music.id, viewer, Role::Viewer).unwrap();
    state
        .service
        .save_item(
            &actor,
            ItemId::new(),
            collector_app::SaveItemCommand {
                collection_id: music.id,
                title: "No cover yet".into(),
                subtitle: String::new(),
                domain: ModuleData {
                    module: ModuleId("org.junk.music".into()),
                    schema_version: 1,
                    payload: RawJson::from_value(serde_json::json!({})),
                },
                identity: IdentityState::Tentative,
                translations: vec![],
                identifiers: vec![],
                wishlist: false,
            },
            Revision(0),
            &command(),
        )
        .unwrap();
    let (owner_token, _) = state.store.issue_session(owner, "browser").unwrap();
    let (viewer_token, _) = state.store.issue_session(viewer, "browser").unwrap();
    let app = router(state.clone());
    let get = |uri: String, token: String| {
        let app = app.clone();
        async move {
            let response = app
                .oneshot(
                    Request::builder()
                        .uri(uri)
                        .header("authorization", format!("Bearer {token}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), 256 * 1024)
                .await
                .unwrap();
            (
                status,
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap_or_default(),
            )
        }
    };
    // The reason filter is scoped to the collection's type.
    let codes = |value: &serde_json::Value| {
        value
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|group| group["reasons"].as_array().unwrap())
            .map(|option| option["code"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    let (status, options) = get(
        format!("/api/v1/review/reasons?collection_id={}", music.id),
        owner_token.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let music_codes = codes(&options);
    assert!(music_codes.contains(&"grouping_proposal".into()));
    assert!(!music_codes.contains(&"no_catalog".into()));
    let (_, options) = get(
        format!("/api/v1/review/reasons?collection_id={}", games.id),
        owner_token.clone(),
    )
    .await;
    let game_codes = codes(&options);
    for album_only in ["grouping_proposal", "discs_need_numbers", "missing_artwork"] {
        assert!(
            !game_codes.contains(&album_only.to_string()),
            "{album_only}"
        );
    }
    assert!(game_codes.contains(&"no_catalog".into()));
    // Across collections, each type the person curates is its own group.
    let (status, groups) = get("/api/v1/review/reasons".into(), owner_token.clone()).await;
    assert_eq!(status, StatusCode::OK);
    let groups = groups.as_array().unwrap();
    assert_eq!(groups.len(), 2, "{groups:?}");
    for group in groups {
        let own = codes(&serde_json::Value::Array(vec![group.clone()]));
        if group["module"] == "org.junk.games" {
            assert_eq!(own, game_codes);
        } else {
            assert_eq!(own, music_codes);
        }
        assert!(!group["label"].as_str().unwrap().is_empty());
    }
    let (status, groups) = get("/api/v1/review/reasons".into(), viewer_token.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        groups.as_array().unwrap().is_empty(),
        "a viewer curates nothing"
    );
    // Rows carry each reason's level, words and ways out.
    let (status, page) = get(
        format!(
            "/api/v1/library-care/metadata?collection_id={}&needs_attention=true&include_polish=true",
            music.id
        ),
        owner_token.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let reasons = &page["items"][0]["reasons"];
    let cover = reasons
        .as_array()
        .unwrap()
        .iter()
        .find(|reason| reason["code"] == "missing_artwork")
        .unwrap();
    assert_eq!(cover["level"], "polish");
    assert_eq!(cover["label"], "No cover");
    assert_eq!(cover["sentence"], "This album has no cover yet.");
    assert_eq!(cover["ways_out"][0]["action"], "add_cover");
    assert_eq!(cover["ways_out"][1]["action"], "accept_as_is");
    assert_eq!(cover["ways_out"][1]["label"], "None exists");
    // Without nice-to-haves the cover-only entry is not under Needs you.
    let (_, page) = get(
        format!(
            "/api/v1/library-care/metadata?collection_id={}&needs_attention=true",
            music.id
        ),
        owner_token.clone(),
    )
    .await;
    assert!(page["items"].as_array().unwrap().is_empty());
    let (status, counts) = get(
        format!("/api/v1/review/counts?collection_id={}", music.id),
        owner_token.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(counts["needs_you"], 0);
    assert_eq!(counts["nice_to_haves"], 1);
    assert_eq!(counts["needs_you_with_polish"], 1);
    assert_eq!(counts["working"], 0);
    assert_eq!(counts["done_recently"], 0);
    // Counts follow the list's filters: a search or reason that leaves the
    // entry out leaves it out of the count too.
    for (filter, nice) in [
        ("search=no-such-words", 0),
        ("reason=missing_artwork", 1),
        ("reason=grouping_proposal", 0),
    ] {
        let (status, counts) = get(
            format!("/api/v1/review/counts?collection_id={}&{filter}", music.id),
            owner_token.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{filter}");
        assert_eq!(counts["nice_to_haves"], nice, "{filter}");
        let (_, page) = get(
            format!(
                "/api/v1/library-care/metadata?collection_id={}&needs_attention=true&include_polish=true&{filter}",
                music.id
            ),
            owner_token.clone(),
        )
        .await;
        assert_eq!(
            page["items"].as_array().unwrap().len() as u64,
            counts["needs_you_with_polish"].as_u64().unwrap(),
            "{filter}"
        );
    }
    // Across collections, a reason is filtered for one type: the music
    // entry's missing cover is not listed or counted for video games.
    for (module, rows) in [("org.junk.music", 1), ("org.junk.games", 0)] {
        let (status, counts) = get(
            format!("/api/v1/review/counts?reason=missing_artwork&module={module}"),
            owner_token.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{counts}");
        assert_eq!(counts["needs_you_with_polish"], rows, "{module}");
        let (status, page) = get(
            format!(
                "/api/v1/library-care/metadata?needs_attention=true&include_polish=true&reason=missing_artwork&module={module}"
            ),
            owner_token.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{page}");
        assert_eq!(page["items"].as_array().unwrap().len(), rows, "{module}");
    }
    // Imports without an entry take the same search and reason filters.
    let (status, page) = get(
        format!(
            "/api/v1/ingests?collection_id={}&status=attention&search=folder&reason=import_waiting",
            music.id
        ),
        owner_token.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert!(page["items"].as_array().unwrap().is_empty());
    let (status, done) = get(
        format!("/api/v1/review/done?collection_id={}", music.id),
        owner_token.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(done["items"].as_array().unwrap().is_empty());
    // Review is for curators.
    for uri in [
        format!("/api/v1/review/reasons?collection_id={}", music.id),
        format!("/api/v1/review/counts?collection_id={}", music.id),
        format!("/api/v1/review/done?collection_id={}", music.id),
    ] {
        assert_role_refused(get(uri, viewer_token.clone()).await.0);
    }
}

/// The Library's Needs you mark comes from the listener: a curator browsing
/// through the public listener without curation gets plain rows, never
/// Review's reasons; the private listener marks the same entry.
#[tokio::test]
async fn library_needs_you_follows_the_listener_not_only_the_role() {
    let (_root, state) = state();
    let owner = state
        .store
        .create_user("needs-you-owner", "a long owner password", true)
        .unwrap();
    let actor = Principal {
        user_id: owner,
        administrator: true,
        device_id: None,
    };
    let collection = state
        .service
        .create_collection(
            &test_authentication(&actor),
            typed_collection("Needs you"),
            &command(),
        )
        .unwrap();
    // Two copies of the same track: the album can't play as a whole, which
    // Review lists under Needs you.
    let audio = include_bytes!("../../collector-store/tests/fixtures/digital-audio/01.flac");
    let plan = state
        .service
        .plan_ingest(
            &actor,
            collector_app::PlanIngestCommand {
                collection_id: collection.id,
                packages: vec![collector_app::IngestPackageSelection {
                    album_tracks: None,
                    purchase: None,
                    source: collector_app::ImportSourceSummary {
                        kind: collector_app::ImportSourceKind::Browser,
                        label: None,
                        package_name: "Two copies".into(),
                    },
                    anchor_file_index: None,
                    files: ["01.flac", "alternate.flac"]
                        .into_iter()
                        .map(|name| UploadFile {
                            name: name.into(),
                            bytes: ByteLength(audio.len() as u64),
                            sha256: None,
                            visibility: None,
                        })
                        .collect(),
                }],
            },
        )
        .unwrap();
    let accepted = state
        .service
        .start_ingest(
            &actor,
            collector_app::StartIngestCommand {
                purchase: None,
                clean_reimport: None,
                plan,
                analysis: collector_app::IngestAnalysisPolicy::Automatic,
                enrichment: collector_app::IngestEnrichmentPolicy::None,
                prepare_music: false,
                audio_preparation: None,
                destination: None,
            },
            &command(),
        )
        .unwrap();
    let import = accepted.imports[0].import_id;
    for index in 0..2 {
        state
            .service
            .stage_provisional_import_chunk(&actor, import, index, 0, audio)
            .unwrap();
    }
    for _ in 0..64 {
        if !state.service.run_next_job("needs-you-fixture").unwrap() {
            break;
        }
    }
    state.service.resume_guided_ingests().unwrap();
    while state.service.rebuild_next_library_entry().unwrap() {}
    let (token, _) = state.store.issue_session(owner, "browser").unwrap();
    let mut marks = Vec::new();
    for ingress in [Ingress::Public, Ingress::Private] {
        let mut listener = state.clone();
        listener.ingress = ingress;
        listener.exposure.public_curation = false;
        let response = router(listener)
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/library?collection_id={}", collection.id))
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 256 * 1024)
            .await
            .unwrap();
        let page: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(page["items"].as_array().unwrap().len(), 1);
        marks.push(page["items"][0].get("needs_you").cloned());
    }
    assert_eq!(
        marks[0], None,
        "the browsing listener sent Review's reasons"
    );
    assert!(
        marks[1]
            .as_ref()
            .is_some_and(|mark| mark["sentence"].is_string()),
        "the curation listener lost the mark"
    );
}
