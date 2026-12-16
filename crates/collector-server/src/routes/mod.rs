pub(crate) mod admin;
pub(crate) mod auth;
pub(crate) mod curation;
pub(crate) mod intake;
pub(crate) mod library;
pub(crate) mod media;

pub(crate) use admin::*;
pub(crate) use auth::*;
pub(crate) use curation::*;
pub(crate) use intake::*;
pub(crate) use library::*;
pub(crate) use media::*;

use crate::*;

pub fn router(state: AppState) -> Router {
    let (client_api, _) = client_api_router().split_for_parts();
    let mut router = Router::new()
        .route(
            "/healthz",
            get(|| async { Json(serde_json::json!({"status":"ok"})) }),
        )
        .route("/", get(index))
        .route("/pair", get(index))
        .route("/pair/", get(index))
        .route("/lists", get(index))
        .route("/lists/", get(index))
        // An entry's page and the Settings page; the app reads the rest of
        // the path (tab, section) itself.
        .route("/entry", get(index))
        .route("/entry/", get(index))
        .route("/entry/{*rest}", get(index))
        .route("/settings", get(index))
        .route("/settings/", get(index))
        .route("/settings/{*rest}", get(index))
        .route("/app.js", get(app_js))
        .route("/playback-sw.js", get(local_playback::worker))
        .route("/app.css", get(app_css))
        .route("/security.js", get(security_js))
        .merge(client_api);
    if state.exposure.allows(state.ingress, Surface::Curation) {
        let (curation_api, _) = curation_api_router().split_for_parts();
        router = router
            .route("/purchase-inbox", get(index))
            .route("/purchase-inbox/", get(index))
            .route("/curation.js", get(curation_js))
            .route("/library-care/metadata", get(index))
            .route("/library-care/metadata/", get(index))
            .route("/review", get(index))
            .route("/review/", get(index))
            .route("/library-metadata.js", get(library_metadata_js))
            .route("/imports", get(index))
            .route("/imports/", get(index))
            .route("/library-care/music-preparation", get(index))
            .route("/library-care/music-preparation/", get(index))
            .route("/activity", get(index))
            .route("/activity/", get(index))
            .route("/library-preparation.js", get(library_preparation_js))
            .route("/library-activity.js", get(library_activity_js))
            .route("/library-imports.js", get(library_imports_js))
            .route("/purchase-inbox.js", get(purchase_inbox_js))
            .route("/collection-access.js", get(collection_access_js))
            .merge(curation_api.route_layer(middleware::from_fn_with_state(
                state.clone(),
                authenticated_api,
            )));
    }
    if administration_reachable(&state) {
        let (administration_api, _) = administration_api_router().split_for_parts();
        router = router
            .route("/administration.js", get(administration_js))
            .merge(
                administration_api.route_layer(middleware::from_fn_with_state(
                    state.clone(),
                    administrator_api,
                )),
            );
    }
    router
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(state.clone(), security))
        .with_state(state)
}

pub(crate) fn client_api_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::default()
        .routes(routes!(identity))
        .routes(routes!(local_playback::routes))
        .routes(routes!(local_playback::browser_grant))
        .routes(routes!(remote_media::remote_grant))
        .routes(routes!(remote_media::remote_test))
        .routes(routes!(features))
        .routes(routes!(login))
        .routes(routes!(recover))
        .routes(routes!(logout))
        .routes(routes!(passkeys::register_start))
        .routes(routes!(passkeys::register_finish))
        .routes(routes!(passkeys::login_start))
        .routes(routes!(passkeys::login_finish))
        .routes(routes!(me))
        .routes(routes!(profile, update_profile))
        .routes(routes!(metadata_preferences, update_metadata_preferences))
        .routes(routes!(pairing))
        .routes(routes!(revoke))
        .routes(routes!(sessions))
        .routes(routes!(recovery_codes_status, replace_recovery_codes))
        .routes(routes!(dismiss_recovery_prompt))
        .routes(routes!(change_password))
        .routes(routes!(revoke_other_access))
        .routes(routes!(list_passkeys))
        .routes(routes!(revoke_passkey))
        .routes(routes!(start_enrollment))
        .routes(routes!(approve_enrollment))
        .routes(routes!(preview_enrollment))
        .routes(routes!(enrollment_status))
        .routes(routes!(cancel_native_enrollment))
        .routes(routes!(complete_enrollment))
        .routes(routes!(cancel_enrollment))
        .routes(routes!(native_devices))
        .routes(routes!(renew_native_device))
        .routes(routes!(revoke_native_device))
        .routes(routes!(collection_types))
        .routes(routes!(collection_search))
        .routes(routes!(collection_detail))
        .routes(routes!(collection_lists))
        .routes(routes!(collection_list_view))
        .routes(routes!(browse))
        .routes(routes!(library_entries))
        .routes(routes!(music_search))
        .routes(routes!(music_credit_people))
        .routes(routes!(music_credit_entries))
        .routes(routes!(client_collections))
        .routes(routes!(client_albums))
        .routes(routes!(library_summary))
        .routes(routes!(client_library_summary))
        .routes(routes!(client_track_summary))
        .routes(routes!(client_album_playback))
        .routes(routes!(client_music_tracks))
        .routes(routes!(item))
        .routes(routes!(evidence))
        .routes(routes!(activity, save_activity))
        .routes(routes!(item_asset))
        .routes(routes!(asset_metadata))
        .routes(routes!(asset_original))
        .routes(routes!(asset_text_preview))
        .routes(routes!(asset_thumbnail))
        .routes(routes!(music_track_availability))
        .routes(routes!(music_album_coverage))
        .routes(routes!(media))
        .routes(routes!(music_flac_export))
        .routes(routes!(music_album_zip_export))
        .routes(routes!(music_collection_exports))
        .routes(routes!(music_collection_zip_export))
        .routes(routes!(music_stream))
}

pub(crate) fn curation_api_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::default()
        .routes(routes!(create_collection_list))
        .routes(routes!(update_collection_list))
        .routes(routes!(collection_grants))
        .routes(routes!(managed_collections))
        .routes(routes!(rename_collection))
        .routes(routes!(delete_collection))
        .routes(routes!(collection_deletion_preview))
        .routes(routes!(cancel_collection_work))
        .routes(routes!(
            get_collection_grant,
            set_collection_grant,
            remove_collection_grant
        ))
        .routes(routes!(save_item))
        .routes(routes!(remove_item))
        .routes(routes!(restore_item))
        .routes(routes!(purge_item))
        .routes(routes!(purge_item_files))
        .routes(routes!(create_specimen))
        .routes(routes!(update_specimen, delete_specimen))
        .routes(routes!(create_component))
        .routes(routes!(update_component, remove_component))
        .routes(routes!(start_loan))
        .routes(routes!(return_loan))
        .routes(routes!(correct_loan))
        .routes(routes!(dispose_specimen))
        .routes(routes!(undo_disposal))
        .routes(routes!(verify))
        .routes(routes!(start_processing_operation))
        .routes(routes!(processing_plan))
        .routes(routes!(acquire_accuraterip_snapshot))
        .routes(routes!(capture_processing_summaries))
        .routes(routes!(curation_catalog_snapshots))
        .routes(routes!(create_upload))
        .routes(routes!(create_provisional_import))
        .routes(routes!(create_intake, list_intakes))
        .routes(routes!(intake_detail))
        .routes(
            routes!(append_intake, intake_members).layer(DefaultBodyLimit::max(16 * 1024 * 1024)),
        )
        .routes(routes!(repair_intake_destination))
        .routes(routes!(start_intake))
        .routes(routes!(cancel_intake))
        .routes(routes!(plan_ingest))
        .routes(routes!(suggest_album_groups))
        .routes(routes!(start_ingest, list_ingests))
        .routes(routes!(ingest_detail))
        .routes(routes!(cleanup_ingest_inbox))
        .routes(routes!(discard_ingest))
        .routes(routes!(cancel_ingest))
        .routes(routes!(retry_ingest))
        .routes(routes!(skip_ingest_step))
        .routes(routes!(correct_ingest_association))
        .routes(routes!(provisional_import))
        .routes(routes!(analyze_provisional_import))
        .routes(routes!(review_provisional_import))
        .routes(routes!(publish_provisional_import))
        .routes(
            routes!(stage_provisional_import_chunk).layer(DefaultBodyLimit::max(8 * 1024 * 1024)),
        )
        .routes(routes!(mail_profiles))
        .routes(routes!(discover_profile_folders))
        .routes(routes!(mail_connections))
        .routes(routes!(configure_mail).layer(DefaultBodyLimit::max(16 * 1024)))
        .routes(routes!(purchase_inbox))
        .routes(routes!(review_purchase).layer(DefaultBodyLimit::max(16 * 1024)))
        .routes(routes!(dismiss_purchase))
        .routes(routes!(restore_purchase))
        .routes(routes!(reopen_purchase))
        .routes(routes!(collection_inboxes))
        .routes(routes!(inbox_packages))
        .routes(routes!(stage_inbox_import))
        .routes(routes!(upload, cancel_upload))
        .routes(routes!(commit_upload))
        .routes(routes!(jobs))
        .routes(routes!(work_history, change_work_history))
        .routes(routes!(work_history_entry))
        .routes(routes!(work_jobs))
        .routes(routes!(job))
        .routes(routes!(cancel_job))
        .routes(routes!(retry_job))
        .routes(routes!(dismiss_job))
        .routes(routes!(prepare_music_track))
        .routes(routes!(update_digital_purchase).layer(DefaultBodyLimit::max(16 * 1024)))
        .routes(routes!(music_album_preparation_plan))
        .routes(routes!(prepare_music_album, music_preparation_batches))
        .routes(routes!(music_preparation_batch))
        .routes(routes!(cancel_music_preparation_batch))
        .routes(routes!(retry_music_preparation_batch))
        .routes(routes!(metadata_review, update_metadata_authority))
        .routes(routes!(musicbrainz_editions))
        .routes(routes!(metadata_summary))
        .routes(routes!(identify_game_entry))
        .routes(routes!(resolve_metadata, metadata_resolutions))
        .routes(routes!(find_digital_albums, digital_album_matches))
        .routes(
            routes!(submit_acoustid_fingerprints)
                .layer(DefaultBodyLimit::max(ACOUSTID_SUBMISSION_BODY_LIMIT)),
        )
        .routes(routes!(metadata_care))
        .routes(routes!(collection_metadata_summary))
        .routes(routes!(review_counts))
        .routes(routes!(review_reasons))
        .routes(routes!(review_done))
        .routes(routes!(intake_review_summary))
        .routes(routes!(saved_formats))
        .routes(routes!(remove_saved_format))
        .routes(routes!(preparation_care))
        .routes(routes!(preparation_revision))
        .routes(routes!(discover_bulk_intake).layer(DefaultBodyLimit::max(64 * 1024 * 1024)))
        .routes(routes!(intake_discovery_page))
        .routes(routes!(preview_bulk_library))
        .routes(routes!(start_library_preparation))
        .routes(routes!(bulk_library_page))
        .routes(routes!(bulk_library_detail))
        .routes(routes!(bulk_library_members))
        .routes(routes!(start_bulk_library))
        .routes(routes!(cancel_bulk_library))
        .routes(routes!(retry_bulk_library))
        .routes(routes!(
            cd_library_settings,
            update_cd_library_settings,
            check_accuraterip
        ))
        .routes(routes!(accuraterip_checks))
        .routes(routes!(album_group_proposals))
        .routes(routes!(preview_album_group))
        .routes(routes!(confirm_album_group))
        .routes(routes!(split_item_captures))
        .routes(routes!(acquire_metadata))
        .routes(routes!(complete_metadata_acquisition))
        .routes(routes!(apply_metadata_snapshot))
        .routes(routes!(metadata_artwork_options))
        .routes(routes!(metadata_artwork_preview))
        .routes(routes!(publish_metadata_artwork))
        .routes(routes!(create_asset).layer(DefaultBodyLimit::max(20 * 1024 * 1024)))
        .routes(routes!(update_asset, tombstone_asset))
        .routes(routes!(purge_asset))
        .routes(routes!(hidden_attachments))
        .routes(routes!(hidden_covers))
        .routes(routes!(chunk).layer(DefaultBodyLimit::max(8 * 1024 * 1024)))
        .routes(routes!(cover).layer(DefaultBodyLimit::max(20 * 1024 * 1024)))
}

pub(crate) fn administration_api_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::default()
        .routes(routes!(mail_setup))
        .routes(routes!(connect_bridge).layer(DefaultBodyLimit::max(16 * 1024)))
        .routes(routes!(discover_bridge_folders).layer(DefaultBodyLimit::max(8 * 1024)))
        .routes(routes!(repair_bridge).layer(DefaultBodyLimit::max(16 * 1024)))
        .routes(routes!(settings))
        .routes(routes!(worker_settings, update_worker_settings))
        .routes(routes!(
            audio_connection_settings,
            update_audio_connection_settings
        ))
        .routes(routes!(inboxes))
        .routes(routes!(import_inbox))
        .routes(routes!(create_user))
        .routes(routes!(list_users))
        .routes(routes!(update_user))
        .routes(routes!(reset_user_password))
        .routes(routes!(account_access, change_account_access))
        .routes(routes!(reassign_default_user))
        .routes(routes!(create_collection))
        .routes(routes!(grant))
        .routes(routes!(reindex))
        .routes(routes!(catalog_sources))
        .routes(
            routes!(upload_catalog_snapshot)
                .layer(DefaultBodyLimit::max(collector_app::MAX_DAT_UPLOAD_BYTES)),
        )
        .routes(
            routes!(inspect_catalog_upload)
                .layer(DefaultBodyLimit::max(512 * 1024 * 1024 + 1024 * 1024)),
        )
        .routes(routes!(accept_catalog_upload))
        .routes(routes!(catalog_snapshots, import_catalog_snapshot))
        .routes(routes!(activate_catalog_snapshot))
}

pub fn openapi() -> OpenApi {
    let mut document = client_api_router()
        .merge(curation_api_router())
        .merge(administration_api_router())
        .into_openapi();
    // This enum appears only in a query parameter, so register its component explicitly.
    document
        .components
        .get_or_insert_with(Default::default)
        .schemas
        .insert(
            "PurchaseInboxView".into(),
            <collector_app::PurchaseInboxView as utoipa::PartialSchema>::schema(),
        );
    document.info.title = "Junk Collector API".into();
    document.info.version = "1.0.0".into();
    for (path, item) in &mut document.paths.paths {
        let limit = if path == "/api/v1/mail/connections/{id}"
            || path == "/api/v1/purchase-suggestions/{id}/accept"
        {
            16 * 1024
        } else if path.ends_with("/acoustid-submissions") {
            ACOUSTID_SUBMISSION_BODY_LIMIT
        } else if path.ends_with("/catalog-upload/inspect") {
            512 * 1024 * 1024 + 1024 * 1024
        } else if path.ends_with("/catalog-upload") {
            collector_app::MAX_DAT_UPLOAD_BYTES
        } else if path.ends_with("/cover") || path.ends_with("/assets") {
            20 * 1024 * 1024
        } else if path.ends_with("/files/{index}") {
            8 * 1024 * 1024
        } else {
            2 * 1024 * 1024
        };
        for operation in [
            &mut item.get,
            &mut item.put,
            &mut item.post,
            &mut item.delete,
            &mut item.patch,
        ]
        .into_iter()
        .flatten()
        {
            // OpenAPI 3.1 requires response descriptions. Utoipa 6 omits empty
            // strings, so supply the HTTP reason when an annotation omitted one.
            for (status, response) in &mut operation.responses.responses {
                if let utoipa::openapi::RefOr::T(response) = response
                    && response.description.is_empty()
                {
                    response.description = axum::http::StatusCode::from_bytes(status.as_bytes())
                        .ok()
                        .and_then(|status| status.canonical_reason())
                        .unwrap_or("Response")
                        .to_owned();
                }
            }
            if let Some(utoipa::openapi::RefOr::T(body)) = &mut operation.request_body {
                body.extensions = Some(utoipa::openapi::extensions::Extensions::from_iter([(
                    "x-body-limit-bytes",
                    limit,
                )]));
            }
        }
    }
    document
}
