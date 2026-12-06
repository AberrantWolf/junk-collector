use crate::routes::*;
use crate::*;

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct NewUpload {
    item_id: ItemId,
    expected_revision: Revision,
    files: Vec<UploadFile>,
}

#[derive(Deserialize)]
pub(crate) struct PreparationProfileQuery {
    pub(crate) opus_bitrate_kbps: Option<u16>,
}

#[derive(Deserialize)]
pub(crate) struct PreparationCareQuery {
    collection_id: Option<CollectionId>,
    #[serde(default)]
    search: String,
    needs_attention: Option<bool>,
    cursor: Option<String>,
    limit: Option<u16>,
    opus_bitrate_kbps: Option<u16>,
}

#[utoipa::path(get,path="/api/v1/library-care/music-preparation",params(("collection_id"=Option<CollectionId>,Query),("search"=Option<String>,Query),("needs_attention"=Option<bool>,Query),("cursor"=Option<String>,Query),("limit"=Option<u16>,Query),("opus_bitrate_kbps"=Option<u16>,Query)),responses((status=200,body=collector_app::PreparationCarePage),(status=403),(status=409)))]
pub(crate) async fn preparation_care(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Query(query): Query<PreparationCareQuery>,
) -> ApiResult<Json<collector_app::PreparationCarePage>> {
    let profile = collector_core::ConversionProfile::from_opus_bitrate(query.opus_bitrate_kbps)?;
    let filter = MetadataCareQuery {
        collection_id: query.collection_id,
        search: query.search,
        needs_attention: query.needs_attention.unwrap_or(true),
        reason: None,
        level: None,
        setup_system: None,
        intake_id: None,
        include_polish: false,
        metadata_status: None,
        module: None,
        item_id: None,
        cursor: query.cursor,
        limit: query.limit,
    };
    Ok(Json(
        blocking(move || state.service.preparation_care(&actor, filter, &profile)).await?,
    ))
}

#[utoipa::path(get,path="/api/v1/library-care/music-preparation/revision",responses((status=200,body=String),(status=401)))]
pub(crate) async fn preparation_revision(
    State(state): State<AppState>,
    _: RequestPrincipal,
) -> ApiResult<Json<String>> {
    Ok(Json(
        blocking(move || state.service.preparation_revision()).await?,
    ))
}

#[utoipa::path(post,path="/api/v1/bulk-library/preview",params(("Idempotency-Key"=String,Header)),request_body=collector_app::PreviewBulkLibrary,responses((status=200,body=collector_app::BulkLibrarySummary),(status=403),(status=409)))]
pub(crate) async fn preview_bulk_library(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Json(command): Json<collector_app::PreviewBulkLibrary>,
) -> ApiResult<Json<collector_app::BulkLibrarySummary>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .preview_bulk_library(&actor, command, &context)
        })
        .await?,
    ))
}
#[utoipa::path(post,path="/api/v1/bulk-library/music-preparation",params(("Idempotency-Key"=String,Header)),request_body=collector_app::StartLibraryPreparation,responses((status=200,body=collector_app::BulkLibrarySummary),(status=403),(status=409)))]
pub(crate) async fn start_library_preparation(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Json(command): Json<collector_app::StartLibraryPreparation>,
) -> ApiResult<Json<collector_app::BulkLibrarySummary>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .start_library_preparation(&actor, command, &context)
        })
        .await?,
    ))
}
#[utoipa::path(get,path="/api/v1/bulk-library",params(("collection_id"=Option<CollectionId>,Query),("cursor"=Option<String>,Query),("limit"=Option<u16>,Query),("active"=Option<bool>,Query,description="Only batches still running, newest first; no cursor")),responses((status=200,body=Page<collector_app::BulkLibrarySummary>),(status=403)))]
pub(crate) async fn bulk_library_page(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Query(query): Query<BulkLibraryPageQuery>,
) -> ApiResult<Json<Page<collector_app::BulkLibrarySummary>>> {
    if query.active == Some(true) {
        return Ok(Json(
            blocking(move || {
                state
                    .service
                    .active_bulk_libraries(&actor, query.collection_id, query.limit.unwrap_or(50))
                    .map(|items| Page {
                        items,
                        next_cursor: None,
                    })
            })
            .await?,
        ));
    }
    let after = query
        .cursor
        .map(|v| v.parse())
        .transpose()
        .map_err(|_| Error::Invalid("invalid batch cursor".into()))?;
    Ok(Json(
        blocking(move || {
            state.service.bulk_library_page(
                &actor,
                query.collection_id,
                after,
                query.limit.unwrap_or(50),
            )
        })
        .await?,
    ))
}
#[utoipa::path(get,path="/api/v1/bulk-library/{id}",params(("id"=JobId,Path)),responses((status=200,body=collector_app::BulkLibrarySummary),(status=403)))]
pub(crate) async fn bulk_library_detail(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<JobId>,
) -> ApiResult<Json<collector_app::BulkLibrarySummary>> {
    Ok(Json(
        blocking(move || state.service.bulk_library(&actor, id)).await?,
    ))
}
#[utoipa::path(get,path="/api/v1/bulk-library/{id}/members",params(("id"=JobId,Path),("cursor"=Option<String>,Query),("limit"=Option<u16>,Query)),responses((status=200,body=Page<collector_app::BulkLibraryMemberView>),(status=403)))]
pub(crate) async fn bulk_library_members(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<JobId>,
    Query(query): Query<IntakePageQuery>,
) -> ApiResult<Json<Page<collector_app::BulkLibraryMemberView>>> {
    let after = query
        .cursor
        .map(|v| v.parse())
        .transpose()
        .map_err(|_| Error::Invalid("invalid batch member cursor".into()))?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .bulk_library_members(&actor, id, after, query.limit.unwrap_or(50))
        })
        .await?,
    ))
}
#[utoipa::path(post,path="/api/v1/bulk-library/{id}/start",params(("id"=JobId,Path),("Idempotency-Key"=String,Header)),responses((status=200,body=collector_app::BulkLibrarySummary),(status=403),(status=409)))]
pub(crate) async fn start_bulk_library(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<JobId>,
) -> ApiResult<Json<collector_app::BulkLibrarySummary>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || state.service.start_bulk_library(&actor, id, &context)).await?,
    ))
}
#[utoipa::path(post,path="/api/v1/bulk-library/{id}/cancel",params(("id"=JobId,Path),("Idempotency-Key"=String,Header)),responses((status=200,body=collector_app::BulkLibrarySummary),(status=403)))]
pub(crate) async fn cancel_bulk_library(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<JobId>,
) -> ApiResult<Json<collector_app::BulkLibrarySummary>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .change_bulk_library(&actor, id, true, &context)
        })
        .await?,
    ))
}
#[utoipa::path(post,path="/api/v1/bulk-library/{id}/retry",params(("id"=JobId,Path),("Idempotency-Key"=String,Header)),responses((status=200,body=collector_app::BulkLibrarySummary),(status=403),(status=409)))]
pub(crate) async fn retry_bulk_library(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<JobId>,
) -> ApiResult<Json<collector_app::BulkLibrarySummary>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .change_bulk_library(&actor, id, false, &context)
        })
        .await?,
    ))
}

#[derive(Deserialize)]
pub(crate) struct BulkLibraryPageQuery {
    collection_id: Option<CollectionId>,
    cursor: Option<String>,
    limit: Option<u16>,
    active: Option<bool>,
}
#[derive(Deserialize)]
pub(crate) struct IntakePageQuery {
    pub(crate) collection_id: Option<CollectionId>,
    pub(crate) cursor: Option<String>,
    pub(crate) limit: Option<u16>,
}
#[utoipa::path(post,path="/api/v1/intake-discoveries",params(("Idempotency-Key"=String,Header)),request_body=collector_app::DiscoverIngestCommand,responses((status=200,body=collector_app::IntakeDiscovery),(status=403),(status=422)))]
pub(crate) async fn discover_bulk_intake(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Json(command): Json<collector_app::DiscoverIngestCommand>,
) -> ApiResult<Json<collector_app::IntakeDiscovery>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .discover_bulk_intake(&actor, command, &context)
        })
        .await?,
    ))
}
#[derive(Deserialize)]
pub(crate) struct DiscoveryPageQuery {
    cursor: Option<u32>,
    unassigned_cursor: Option<u32>,
}
#[utoipa::path(get,path="/api/v1/intake-discoveries/{id}",params(("id"=JobId,Path),("cursor"=Option<u32>,Query),("unassigned_cursor"=Option<u32>,Query)),responses((status=200,body=collector_app::IntakeDiscoveryPage),(status=403)))]
pub(crate) async fn intake_discovery_page(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<JobId>,
    Query(q): Query<DiscoveryPageQuery>,
) -> ApiResult<Json<collector_app::IntakeDiscoveryPage>> {
    Ok(Json(
        blocking(move || {
            state
                .service
                .intake_discovery_page(&actor, id, q.cursor, q.unassigned_cursor)
        })
        .await?,
    ))
}
#[utoipa::path(post,path="/api/v1/intakes",params(("Idempotency-Key"=String,Header)),request_body=collector_app::CreateIntake,responses((status=200,body=collector_app::IntakeSession),(status=403)))]
pub(crate) async fn create_intake(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Json(command): Json<collector_app::CreateIntake>,
) -> ApiResult<Json<collector_app::IntakeSession>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || state.service.create_intake(&actor, command, &context)).await?,
    ))
}
#[utoipa::path(get,path="/api/v1/intakes",params(("collection_id"=Option<CollectionId>,Query),("cursor"=Option<String>,Query),("limit"=Option<u16>,Query)),responses((status=200,body=Page<collector_app::IntakeSession>),(status=403)))]
pub(crate) async fn list_intakes(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Query(query): Query<IntakePageQuery>,
) -> ApiResult<Json<Page<collector_app::IntakeSession>>> {
    let after = query
        .cursor
        .map(|v| v.parse())
        .transpose()
        .map_err(|_| Error::Invalid("invalid intake cursor".into()))?;
    Ok(Json(
        blocking(move || {
            state.service.intake_sessions(
                &actor,
                query.collection_id,
                after,
                query.limit.unwrap_or(50),
            )
        })
        .await?,
    ))
}
#[utoipa::path(get,path="/api/v1/intakes/{id}",params(("id"=JobId,Path)),responses((status=200,body=collector_app::IntakeSession),(status=403)))]
pub(crate) async fn intake_detail(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<JobId>,
) -> ApiResult<Json<collector_app::IntakeSession>> {
    Ok(Json(
        blocking(move || state.service.intake(&actor, id)).await?,
    ))
}
#[utoipa::path(post,path="/api/v1/intakes/{id}/members",params(("id"=JobId,Path),("Idempotency-Key"=String,Header)),request_body=collector_app::AppendIntake,responses((status=200,body=collector_app::IntakeSession),(status=403),(status=409),(status=422)))]
pub(crate) async fn append_intake(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<JobId>,
    Json(command): Json<collector_app::AppendIntake>,
) -> ApiResult<Json<collector_app::IntakeSession>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .append_intake_with_preflight(&actor, id, command, &context, |plan| {
                    for package in &plan.packages {
                        if package.source.kind == ImportSourceKind::Inbox {
                            let (_, files) = resolve_inbox_package(&state, &package.source)?;
                            if !same_upload_inventory(&files, &package.files) {
                                return Err(Error::Conflict);
                            }
                        }
                    }
                    Ok(())
                })
        })
        .await?,
    ))
}
#[utoipa::path(post,path="/api/v1/album-group-suggestions",request_body=collector_app::SuggestAlbumGroups,responses((status=200,body=collector_app::AlbumGroupSuggestions),(status=403),(status=422)))]
pub(crate) async fn suggest_album_groups(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Json(command): Json<collector_app::SuggestAlbumGroups>,
) -> ApiResult<Json<collector_app::AlbumGroupSuggestions>> {
    Ok(Json(
        blocking(move || state.service.suggest_album_groups(&actor, command)).await?,
    ))
}

#[derive(Deserialize)]
pub(crate) struct IntakeMemberQuery {
    cursor: Option<String>,
    limit: Option<u16>,
    /// Only members that were refused or whose import needs the curator.
    #[serde(default)]
    problems: bool,
}
#[utoipa::path(get,path="/api/v1/intakes/{id}/members",params(("id"=JobId,Path),("cursor"=Option<String>,Query),("limit"=Option<u16>,Query),("problems"=Option<bool>,Query)),responses((status=200,body=Page<collector_app::IntakeMemberView>),(status=403)))]
pub(crate) async fn intake_members(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<JobId>,
    Query(query): Query<IntakeMemberQuery>,
) -> ApiResult<Json<Page<collector_app::IntakeMemberView>>> {
    let after = query
        .cursor
        .map(|v| v.parse())
        .transpose()
        .map_err(|_| Error::Invalid("invalid member cursor".into()))?;
    Ok(Json(
        blocking(move || {
            state.service.intake_member_page(
                &actor,
                id,
                after,
                query.limit.unwrap_or(32),
                query.problems,
            )
        })
        .await?,
    ))
}
#[utoipa::path(post,path="/api/v1/intakes/{id}/members/{position}/destination",params(("id"=JobId,Path),("position"=u32,Path),("Idempotency-Key"=String,Header)),request_body=collector_app::RepairIntakeDestination,responses((status=200,body=collector_app::IntakeSession),(status=403),(status=409)))]
pub(crate) async fn repair_intake_destination(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((id, position)): Path<(JobId, u32)>,
    Json(command): Json<collector_app::RepairIntakeDestination>,
) -> ApiResult<Json<collector_app::IntakeSession>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .repair_intake_destination(&actor, id, position, command, &context)
        })
        .await?,
    ))
}
#[utoipa::path(post,path="/api/v1/intakes/{id}/start",params(("id"=JobId,Path),("Idempotency-Key"=String,Header)),request_body=collector_app::StartIntake,responses((status=200,body=collector_app::IntakeSession),(status=403),(status=409)))]
pub(crate) async fn start_intake(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<JobId>,
    Json(command): Json<collector_app::StartIntake>,
) -> ApiResult<Json<collector_app::IntakeSession>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || state.service.start_intake(&actor, id, command, &context)).await?,
    ))
}
#[utoipa::path(post,path="/api/v1/intakes/{id}/cancel",params(("id"=JobId,Path),("Idempotency-Key"=String,Header)),responses((status=200,body=collector_app::IntakeSession),(status=403)))]
pub(crate) async fn cancel_intake(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<JobId>,
) -> ApiResult<Json<collector_app::IntakeSession>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || state.service.cancel_intake(&actor, id, &context)).await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/ingests/plan", request_body = PlanIngestCommand, responses((status = 200, body = IngestPlan), (status = 403), (status = 409), (status = 422)))]
pub(crate) async fn plan_ingest(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Json(mut command): Json<PlanIngestCommand>,
) -> ApiResult<Json<IngestPlan>> {
    Ok(Json(
        blocking(move || {
            state
                .service
                .authorize(&actor, command.collection_id, Action::Curate)?;
            for package in &mut command.packages {
                if package.source.kind == ImportSourceKind::Inbox {
                    let (_, mut files) = resolve_inbox_package(&state, &package.source)?;
                    if !package.files.is_empty() {
                        if !same_upload_inventory(&files, &package.files) {
                            return Err(Error::Conflict);
                        }
                        files = package.files.clone();
                    }
                    package.files = files;
                }
            }
            state.service.plan_ingest(&actor, command)
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/ingests", params(("Idempotency-Key" = String, Header)), request_body = StartIngestCommand, responses((status = 202, body = collector_app::AcceptedIngest), (status = 403), (status = 409), (status = 422)))]
pub(crate) async fn start_ingest(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Json(command): Json<StartIngestCommand>,
) -> ApiResult<Response> {
    let context = command_context(&headers)?;
    let accepted = blocking(move || {
        let mut inbox_paths = Vec::new();
        let accepted =
            state
                .service
                .start_ingest_with_preflight(&actor, command, &context, |plan| {
                    for package in &plan.packages {
                        if package.source.kind == ImportSourceKind::Inbox {
                            let (path, current_files) =
                                resolve_inbox_package(&state, &package.source)?;
                            if !same_upload_inventory(&current_files, &package.files) {
                                return Err(Error::Conflict);
                            }
                            inbox_paths.push((package.position, path));
                        }
                    }
                    Ok(())
                })?;
        // Best-effort dispatch uses the already validated path. Receipt replay
        // does not resolve mutable inbox configuration; the sweep closes crash gaps.
        for (position, path) in inbox_paths {
            if let (Some(import), Some(path)) =
                (accepted.imports.get(position as usize), path.to_str())
                && let Err(error) = state
                    .service
                    .ensure_guided_inbox_staging(import.import_id, path)
            {
                tracing::warn!(%error, "accepted inbox staging deferred to recovery");
            }
        }
        Ok(accepted)
    })
    .await?;
    Ok((StatusCode::ACCEPTED, Json(accepted)).into_response())
}

#[derive(Deserialize)]
pub(crate) struct IngestPageQuery {
    collection_id: Option<CollectionId>,
    status: Option<collector_app::IngestListStatus>,
    intake_id: Option<JobId>,
    #[serde(default)]
    search: String,
    reason: Option<collector_app::MetadataReviewReason>,
    module: Option<ModuleId>,
    cursor: Option<String>,
    limit: Option<u16>,
}

#[utoipa::path(get, path = "/api/v1/ingests", params(("collection_id" = Option<CollectionId>, Query), ("status" = Option<String>, Query, description = "active, attention, added or inbox_files (finished imports whose server folder files are still there)"), ("intake_id" = Option<JobId>, Query), ("search" = Option<String>, Query, description = "with status=attention: words in the folder name"), ("reason" = Option<collector_app::MetadataReviewReason>, Query, description = "with status=attention: only imports with this Review reason"), ("module" = Option<ModuleId>, Query, description = "with status=attention: only imports into collections of this type"), ("cursor" = Option<String>, Query), ("limit" = Option<u16>, Query)), responses((status = 200, body = Page<IngestSummary>), (status = 403), (status = 422)))]
pub(crate) async fn list_ingests(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Query(query): Query<IngestPageQuery>,
) -> ApiResult<Json<Page<IngestSummary>>> {
    let cursor = query
        .cursor
        .map(|value| value.parse())
        .transpose()
        .map_err(|_| Error::Invalid("invalid Import cursor".into()))?;
    if query.status == Some(collector_app::IngestListStatus::InboxFiles) {
        return Ok(Json(
            blocking(move || {
                state.service.inbox_files_page(
                    &actor,
                    query.collection_id,
                    query.intake_id,
                    cursor,
                    query.limit.unwrap_or(50),
                    |id, source| inbox_package_present(&state.inboxes, id, source),
                )
            })
            .await?,
        ));
    }
    Ok(Json(
        blocking(move || {
            state.service.ingest_page(
                &actor,
                collector_app::IngestListFilter {
                    collection: query.collection_id,
                    status: query.status,
                    intake: query.intake_id,
                    search: query.search,
                    reason: query.reason,
                    module: query.module,
                },
                cursor,
                query.limit.unwrap_or(50),
            )
        })
        .await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/ingests/{id}", params(("id" = ImportId, Path)), responses((status = 200, body = IngestDetail), (status = 403), (status = 404)))]
pub(crate) async fn ingest_detail(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<ImportId>,
) -> ApiResult<Json<IngestDetail>> {
    Ok(Json(
        blocking(move || state.service.ingest_detail(&actor, id)).await?,
    ))
}

#[utoipa::path(post, path="/api/v1/ingests/{id}/inbox-cleanup", params(("id"=ImportId,Path),("Idempotency-Key"=String,Header)), request_body=collector_app::CleanupInboxCommand, responses((status=202,body=JobId),(status=403),(status=404),(status=409),(status=422)))]
pub(crate) async fn cleanup_ingest_inbox(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ImportId>,
    Json(command): Json<collector_app::CleanupInboxCommand>,
) -> ApiResult<Response> {
    let context = command_context(&headers)?;
    let job = blocking(move || {
        state
            .service
            .request_inbox_cleanup(&actor, id, command, &context, |source| {
                if !inbox_package_present(&state.inboxes, id, source) {
                    return Err(Error::Invalid(collector_app::INBOX_FILES_GONE.into()));
                }
                let (path, _) = resolve_inbox_package(&state, source)?;
                path.into_os_string()
                    .into_string()
                    .map_err(|_| Error::Invalid("Inbox path must be UTF-8".into()))
            })
    })
    .await?;
    Ok((StatusCode::ACCEPTED, Json(job)).into_response())
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct DiscardIngestCommand {
    expected_revision: u64,
}

#[utoipa::path(post, path = "/api/v1/ingests/{id}/discard", params(("id" = ImportId, Path), ("Idempotency-Key" = String, Header)), request_body = DiscardIngestCommand, responses((status = 200, body = IngestDiscardResult), (status = 403), (status = 404), (status = 409)))]
pub(crate) async fn discard_ingest(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ImportId>,
    Json(command): Json<DiscardIngestCommand>,
) -> ApiResult<Json<IngestDiscardResult>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .discard_ingest(&actor, id, command.expected_revision, &context)
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/ingests/{id}/cancel", params(("id" = ImportId, Path), ("Idempotency-Key" = String, Header)), request_body = DiscardIngestCommand, responses((status = 200, body = IngestDetail), (status = 403), (status = 404), (status = 409)))]
pub(crate) async fn cancel_ingest(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ImportId>,
    Json(command): Json<DiscardIngestCommand>,
) -> ApiResult<Json<IngestDetail>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .cancel_ingest(&actor, id, command.expected_revision, &context)
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/ingests/{id}/retry", params(("id" = ImportId, Path), ("Idempotency-Key" = String, Header)), request_body = RetryIngestCommand, responses((status = 200, body = IngestDetail), (status = 403), (status = 404), (status = 409)))]
pub(crate) async fn retry_ingest(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ImportId>,
    Json(command): Json<RetryIngestCommand>,
) -> ApiResult<Json<IngestDetail>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || state.service.retry_ingest(&actor, id, command, &context)).await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/ingests/{id}/skip", params(("id" = ImportId, Path), ("Idempotency-Key" = String, Header)), request_body = SkipIngestStepCommand, responses((status = 200, body = IngestDetail), (status = 403), (status = 404), (status = 409), (status = 422)))]
pub(crate) async fn skip_ingest_step(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ImportId>,
    Json(command): Json<SkipIngestStepCommand>,
) -> ApiResult<Json<IngestDetail>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .skip_ingest_step(&actor, id, command, &context)
        })
        .await?,
    ))
}

#[utoipa::path(put, path = "/api/v1/ingests/{id}/association", params(("id" = ImportId, Path), ("Idempotency-Key" = String, Header)), request_body = CorrectIngestAssociationCommand, responses((status = 200, body = IngestDetail), (status = 403), (status = 404), (status = 409), (status = 422)))]
pub(crate) async fn correct_ingest_association(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ImportId>,
    Json(command): Json<CorrectIngestAssociationCommand>,
) -> ApiResult<Json<IngestDetail>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .correct_ingest_association(&actor, id, command, &context)
        })
        .await?,
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct NewProvisionalImport {
    collection_id: CollectionId,
    package_name: String,
    files: Vec<UploadFile>,
}

#[utoipa::path(post, path = "/api/v1/imports", params(("Idempotency-Key" = String, Header)), request_body = NewProvisionalImport, responses((status = 200, body = ImportView), (status = 403), (status = 409)))]
pub(crate) async fn create_provisional_import(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Json(input): Json<NewProvisionalImport>,
) -> ApiResult<Json<ImportView>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state.service.create_provisional_import(
                &actor,
                CreateImportCommand {
                    collection_id: input.collection_id,
                    source: ImportSourceSummary {
                        kind: ImportSourceKind::Browser,
                        label: None,
                        package_name: input.package_name,
                    },
                    files: input.files,
                    association: CaptureAssociation::default(),
                    expected_item_revision: None,
                },
                &context,
            )
        })
        .await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/imports/{id}", params(("id" = ImportId, Path)), responses((status = 200, body = ImportView), (status = 404)))]
pub(crate) async fn provisional_import(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<ImportId>,
) -> ApiResult<Json<ImportView>> {
    Ok(Json(
        blocking(move || state.service.provisional_import(&actor, id)).await?,
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct AnalyzeProvisionalImport {
    module: ModuleId,
}

#[utoipa::path(post, path = "/api/v1/captures/{id}/operations/plan", params(("id" = CaptureId, Path)), request_body = StartProcessingCommand, responses((status = 200, body = collector_app::ScanPlan), (status = 400), (status = 403), (status = 404)))]
pub(crate) async fn processing_plan(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<CaptureId>,
    Json(input): Json<StartProcessingCommand>,
) -> ApiResult<Json<collector_app::ScanPlan>> {
    Ok(Json(
        blocking(move || state.service.processing_plan(&actor, id, input)).await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/captures/{id}/operations", params(("id" = CaptureId, Path), ("Idempotency-Key" = String, Header)), request_body = StartProcessingCommand, responses((status = 202, body = serde_json::Value), (status = 400), (status = 403), (status = 404), (status = 409)))]
pub(crate) async fn start_processing_operation(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<CaptureId>,
    Json(input): Json<StartProcessingCommand>,
) -> ApiResult<Response> {
    let context = command_context(&headers)?;
    let job_id = blocking(move || {
        state
            .service
            .enqueue_processing_operation(&actor, id, input, &context)
    })
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({"job_id":job_id})),
    )
        .into_response())
}

#[utoipa::path(post, path = "/api/v1/captures/{id}/accuraterip-snapshots", params(("id" = CaptureId, Path), ("Idempotency-Key" = String, Header)), request_body = AcquireAccurateRipCommand, responses((status = 202, body = serde_json::Value), (status = 400), (status = 403), (status = 404), (status = 409)))]
pub(crate) async fn acquire_accuraterip_snapshot(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<CaptureId>,
    Json(input): Json<AcquireAccurateRipCommand>,
) -> ApiResult<Response> {
    let context = command_context(&headers)?;
    let job_id = blocking(move || {
        state
            .service
            .enqueue_accuraterip_acquisition(&actor, id, input, &context)
    })
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({"job_id":job_id})),
    )
        .into_response())
}

#[derive(Deserialize)]
pub(crate) struct ProcessingPageQuery {
    representation_id: RepresentationId,
    cursor: Option<String>,
    limit: Option<u16>,
}

#[utoipa::path(get, path = "/api/v1/captures/{id}/operations", params(("id" = CaptureId, Path), ("representation_id" = RepresentationId, Query), ("cursor" = Option<String>, Query), ("limit" = Option<u16>, Query)), responses((status = 200, body = Page<ProcessingSummary>), (status = 400), (status = 403), (status = 404)))]
pub(crate) async fn capture_processing_summaries(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<CaptureId>,
    Query(query): Query<ProcessingPageQuery>,
) -> ApiResult<Json<Page<ProcessingSummary>>> {
    let after = query
        .cursor
        .map(|value| value.parse())
        .transpose()
        .map_err(|_| Error::Invalid("invalid processing cursor".into()))?;
    Ok(Json(
        blocking(move || {
            state.service.capture_processing_summaries(
                &actor,
                id,
                query.representation_id,
                after,
                query.limit.unwrap_or(50),
            )
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/imports/{id}/analysis", params(("id" = ImportId, Path), ("Idempotency-Key" = String, Header)), request_body = AnalyzeProvisionalImport, responses((status = 202, body = serde_json::Value), (status = 404), (status = 409)))]
pub(crate) async fn analyze_provisional_import(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ImportId>,
    Json(input): Json<AnalyzeProvisionalImport>,
) -> ApiResult<Response> {
    let context = command_context(&headers)?;
    let job_id = blocking(move || {
        state
            .service
            .enqueue_import_analysis(&actor, id, input.module, &context)
    })
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({"job_id":job_id})),
    )
        .into_response())
}

#[utoipa::path(put, path = "/api/v1/imports/{id}/review", params(("id" = ImportId, Path), ("Idempotency-Key" = String, Header)), request_body = ReviewImportCommand, responses((status = 200, body = ImportView), (status = 404), (status = 409)))]
pub(crate) async fn review_provisional_import(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ImportId>,
    Json(command): Json<ReviewImportCommand>,
) -> ApiResult<Json<ImportView>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .review_provisional_import(&actor, id, command, &context)
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/imports/{id}/publish", params(("id" = ImportId, Path), ("Idempotency-Key" = String, Header)), responses((status = 202, body = serde_json::Value), (status = 404), (status = 409)))]
pub(crate) async fn publish_provisional_import(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ImportId>,
) -> ApiResult<Response> {
    let context = command_context(&headers)?;
    let job_id = blocking(move || {
        state
            .service
            .enqueue_import_publication(&actor, id, &context)
    })
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({"job_id":job_id})),
    )
        .into_response())
}

#[utoipa::path(put, path = "/api/v1/imports/{id}/files/{index}", params(("id" = ImportId, Path), ("index" = usize, Path), ("offset" = u64, Query)), request_body(content = String, content_type = "application/octet-stream"), responses((status = 200, body = ImportView), (status = 404), (status = 409), (status = 413)))]
pub(crate) async fn stage_provisional_import_chunk(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path((id, index)): Path<(ImportId, usize)>,
    Query(query): Query<Offset>,
    body: axum::body::Bytes,
) -> ApiResult<Json<ImportView>> {
    Ok(Json(
        blocking(move || {
            state
                .service
                .stage_provisional_import_chunk(&actor, id, index, query.offset, &body)
        })
        .await?,
    ))
}

#[derive(serde::Serialize, utoipa::ToSchema)]
pub(crate) struct InboxSourceView {
    label: String,
    packages: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct InboxListQuery {
    packages: Option<bool>,
}

#[derive(Deserialize)]
pub(crate) struct InboxPackagesQuery {
    search: Option<String>,
    cursor: Option<String>,
    limit: Option<u16>,
}

#[derive(serde::Serialize, utoipa::ToSchema)]
pub(crate) struct InboxPackagePage {
    items: Vec<String>,
    next_cursor: Option<String>,
}

pub(crate) fn paged_inbox_packages(
    root: &std::path::Path,
    query: InboxPackagesQuery,
) -> Result<InboxPackagePage> {
    let root = std::fs::canonicalize(root).map_err(|error| Error::Storage(error.to_string()))?;
    let limit = query.limit.unwrap_or(50).clamp(1, 100) as usize;
    let search = query.search.unwrap_or_default().to_lowercase();
    let mut items = Vec::with_capacity(limit + 1);
    for entry in std::fs::read_dir(root).map_err(|error| Error::Storage(error.to_string()))? {
        let entry = entry.map_err(|error| Error::Storage(error.to_string()))?;
        let metadata = std::fs::symlink_metadata(entry.path())
            .map_err(|error| Error::Storage(error.to_string()))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !(metadata.is_dir() || metadata.is_file())
            || collector_app::is_intake_housekeeping(&name, metadata.is_dir())
            || collector_app::is_inbox_cleanup_directory(&name)
            || metadata.file_type().is_symlink()
            || name.is_empty()
            || name.contains(['/', '\\'])
            || matches!(name.as_str(), "." | "..")
            || query.cursor.as_ref().is_some_and(|cursor| &name <= cursor)
            || !name.to_lowercase().contains(&search)
        {
            continue;
        }
        items.push(name);
        items.sort_unstable();
        if items.len() > limit + 1 {
            items.pop();
        }
    }
    let next_cursor = if items.len() > limit {
        items.truncate(limit);
        items.last().cloned()
    } else {
        None
    };
    Ok(InboxPackagePage { items, next_cursor })
}

pub(crate) fn direct_inbox_packages(root: &std::path::Path) -> Result<Vec<String>> {
    let root = std::fs::canonicalize(root).map_err(|error| Error::Storage(error.to_string()))?;
    let mut packages = Vec::new();
    for entry in std::fs::read_dir(root).map_err(|error| Error::Storage(error.to_string()))? {
        let entry = entry.map_err(|error| Error::Storage(error.to_string()))?;
        let metadata = std::fs::symlink_metadata(entry.path())
            .map_err(|error| Error::Storage(error.to_string()))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if (metadata.is_dir() || metadata.is_file())
            && !collector_app::is_intake_housekeeping(&name, metadata.is_dir())
            && !collector_app::is_inbox_cleanup_directory(&name)
            && !metadata.file_type().is_symlink()
            && !name.is_empty()
            && !name.contains(['/', '\\'])
            && !matches!(name.as_str(), "." | "..")
        {
            packages.push(name);
        }
    }
    packages.sort();
    Ok(packages)
}

pub(crate) fn resolve_inbox_package(
    state: &AppState,
    source: &ImportSourceSummary,
) -> Result<(std::path::PathBuf, Vec<UploadFile>)> {
    resolve_inbox_package_retaining(state, source, None)
}

/// Whether an import's folder or file is still in its server folder, either
/// under its own name or in the recovery folder an interrupted removal left
/// (asking again resumes that removal). Existence checks only, never a read
/// of the contents. False when the server folder is no longer configured or
/// the name could not be one of its direct children.
pub(crate) fn inbox_package_present(
    inboxes: &std::collections::BTreeMap<String, std::path::PathBuf>,
    id: ImportId,
    source: &ImportSourceSummary,
) -> bool {
    let Some(root) = source.label.as_ref().and_then(|label| inboxes.get(label)) else {
        return false;
    };
    let name = source.package_name.as_str();
    if name.is_empty() || name.contains(['/', '\\']) || matches!(name, "." | "..") {
        return false;
    }
    std::fs::symlink_metadata(root.join(name)).is_ok()
        || std::fs::symlink_metadata(root.join(format!(".collector-cleanup-{id}"))).is_ok()
}

pub(crate) fn resolve_inbox_package_retaining(
    state: &AppState,
    source: &ImportSourceSummary,
    retained: Option<&[String]>,
) -> Result<(std::path::PathBuf, Vec<UploadFile>)> {
    let label = source
        .label
        .as_ref()
        .ok_or_else(|| Error::Invalid("an inbox package requires an inbox label".into()))?;
    if source.package_name.is_empty()
        || source.package_name.contains(['/', '\\'])
        || matches!(source.package_name.as_str(), "." | "..")
        || (retained.is_none()
            && (collector_app::is_intake_housekeeping(&source.package_name, true)
                || collector_app::is_inbox_cleanup_directory(&source.package_name)))
    {
        return Err(Error::Invalid(
            "select a direct inbox file or directory".into(),
        ));
    }
    let root = state.inboxes.get(label).ok_or(Error::NotFound)?;
    let canonical_root =
        std::fs::canonicalize(root).map_err(|error| Error::Storage(error.to_string()))?;
    let unresolved = root.join(&source.package_name);
    let metadata = std::fs::symlink_metadata(&unresolved)
        .map_err(|error| Error::Storage(error.to_string()))?;
    let path =
        std::fs::canonicalize(&unresolved).map_err(|error| Error::Storage(error.to_string()))?;
    if metadata.file_type().is_symlink()
        || !(metadata.is_dir() || metadata.is_file())
        || !path.starts_with(canonical_root)
    {
        return Err(Error::Forbidden);
    }
    let files = Store::inventory_directory_retaining(&path, retained.unwrap_or_default())?;
    Ok((path, files))
}

/// The one-time release of importer-suggested album titles saved as typed.
/// Failures are logged; the entries involved are looked at again next pass.
pub(crate) fn release_suggested_album_titles(state: &AppState) {
    match state.service.release_suggested_album_titles() {
        Ok(outcome) => {
            for (item, error) in outcome.failed {
                tracing::warn!(%item, %error, "suggested album title release deferred");
            }
        }
        Err(error) => tracing::warn!(%error, "suggested album title release deferred"),
    }
}

pub(crate) fn recover_guided_inbox_staging(state: &AppState) -> Result<()> {
    let mut after = None;
    loop {
        let imports = state.service.resumable_guided_inbox_imports(after)?;
        if imports.is_empty() {
            break;
        }
        after = imports.last().map(|value| value.id);
        for import in imports {
            let retained = import
                .files
                .iter()
                .map(|file| file.name.clone())
                .collect::<Vec<_>>();
            let (path, current) = match resolve_inbox_package_retaining(
                state,
                &import.source,
                Some(&retained),
            ) {
                Ok(value) => value,
                Err(error) => {
                    state.service.report_guided_staging_failure(
                        import.id,
                        "The server folder is missing; put it back or discard this import.",
                    )?;
                    tracing::warn!(import_id=%import.id, %error, "guided inbox source is unavailable during recovery");
                    continue;
                }
            };
            let by_name = current
                .iter()
                .map(|file| (file.name.as_str(), file))
                .collect::<std::collections::BTreeMap<_, _>>();
            if current.len() != import.files.len()
                || import.files.iter().any(|declared| {
                    by_name.get(declared.name.as_str()).is_none_or(|source| {
                        source.bytes != declared.bytes
                            || source
                                .sha256
                                .as_ref()
                                .zip(declared.digest.as_ref())
                                .is_some_and(|(source, declared)| source != &declared.hex)
                    })
                })
            {
                state.service.report_guided_staging_failure(
                    import.id,
                    "The server folder's files changed; put them back, or discard this import and check the folder again.",
                )?;
                tracing::warn!(import_id=%import.id, "guided inbox inventory changed before recovery");
                continue;
            }
            let source = path
                .to_str()
                .ok_or_else(|| Error::Invalid("inbox source path must be UTF-8".into()))?;
            if let Err(error) = state.service.ensure_guided_inbox_staging(import.id, source) {
                tracing::warn!(import_id=%import.id, %error, "guided inbox staging recovery was deferred");
            }
        }
    }
    Ok(())
}

#[utoipa::path(get, path = "/api/v1/collections/{id}/inboxes", params(("id" = CollectionId, Path), ("packages" = Option<bool>, Query)), responses((status = 200, body = Vec<InboxSourceView>), (status = 403)))]
pub(crate) async fn collection_inboxes(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<CollectionId>,
    Query(query): Query<InboxListQuery>,
) -> ApiResult<Json<Vec<InboxSourceView>>> {
    let inboxes = state.inboxes.clone();
    Ok(Json(
        blocking(move || {
            state.service.authorize(&actor, id, Action::Curate)?;
            inboxes
                .iter()
                .map(|(label, root)| {
                    Ok(InboxSourceView {
                        label: label.clone(),
                        packages: if query.packages == Some(false) {
                            Vec::new()
                        } else {
                            direct_inbox_packages(root)?
                        },
                    })
                })
                .collect::<Result<Vec<_>>>()
        })
        .await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/collections/{id}/inboxes/{label}/packages", params(("id" = CollectionId, Path), ("label" = String, Path), ("search" = Option<String>, Query), ("cursor" = Option<String>, Query), ("limit" = Option<u16>, Query)), responses((status = 200, body = InboxPackagePage), (status = 403), (status = 404)))]
pub(crate) async fn inbox_packages(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path((id, label)): Path<(CollectionId, String)>,
    Query(query): Query<InboxPackagesQuery>,
) -> ApiResult<Json<InboxPackagePage>> {
    let inboxes = state.inboxes.clone();
    Ok(Json(
        blocking(move || {
            state.service.authorize(&actor, id, Action::Curate)?;
            let root = inboxes.get(&label).ok_or(Error::NotFound)?;
            paged_inbox_packages(root, query)
        })
        .await?,
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct StageInboxImport {
    package: String,
}

#[derive(serde::Serialize, utoipa::ToSchema)]
pub(crate) struct StagedInboxImport {
    import: ImportView,
    job_id: JobId,
}

#[utoipa::path(post, path = "/api/v1/collections/{collection}/inboxes/{label}/stage", params(("collection" = CollectionId, Path), ("label" = String, Path), ("Idempotency-Key" = String, Header)), request_body = StageInboxImport, responses((status = 202, body = StagedInboxImport), (status = 403), (status = 409)))]
pub(crate) async fn stage_inbox_import(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((collection, label)): Path<(CollectionId, String)>,
    Json(input): Json<StageInboxImport>,
) -> ApiResult<Response> {
    let context = command_context(&headers)?;
    state
        .service
        .authorize(&actor, collection, Action::Curate)?;
    if input.package.is_empty()
        || input.package.contains(['/', '\\'])
        || matches!(input.package.as_str(), "." | "..")
        || collector_app::is_intake_housekeeping(&input.package, true)
    {
        return Err(Error::Invalid("select a direct inbox file or directory".into()).into());
    }
    let root = state.inboxes.get(&label).ok_or(Error::NotFound)?.clone();
    let source = root.join(&input.package);
    let package = input.package;
    let (source, files) = blocking(move || {
        let root = std::fs::canonicalize(root).map_err(|e| Error::Storage(e.to_string()))?;
        let metadata =
            std::fs::symlink_metadata(&source).map_err(|e| Error::Storage(e.to_string()))?;
        let path = std::fs::canonicalize(&source).map_err(|e| Error::Storage(e.to_string()))?;
        if metadata.file_type().is_symlink()
            || !(metadata.is_dir() || metadata.is_file())
            || !path.starts_with(root)
        {
            return Err(Error::Forbidden);
        }
        let files = Store::inventory_directory(&path)?;
        Ok((path, files))
    })
    .await?;
    let import = state.service.create_provisional_import(
        &actor,
        CreateImportCommand {
            collection_id: collection,
            source: ImportSourceSummary {
                kind: ImportSourceKind::Inbox,
                label: Some(label),
                package_name: package,
            },
            files,
            association: CaptureAssociation::default(),
            expected_item_revision: None,
        },
        &context,
    )?;
    let source_locator = source
        .to_str()
        .ok_or_else(|| Error::Invalid("inbox source path must be UTF-8".into()))?;
    let job_id =
        state
            .service
            .enqueue_inbox_import_staging(&actor, import.id, source_locator, &context)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(StagedInboxImport { import, job_id }),
    )
        .into_response())
}

pub(crate) fn compatibility_upload(user_id: UserId, import: ImportView) -> Result<Upload> {
    let item_id = import
        .association
        .item_id
        .ok_or_else(|| Error::Storage("legacy upload Import lost its Item association".into()))?;
    let expected_revision = import
        .expected_item_revision
        .ok_or_else(|| Error::Storage("legacy upload Import lost its Item revision".into()))?;
    let state = match import.phase {
        collector_app::ImportPhase::Staging
            if import.files.iter().all(|file| file.received_bytes.0 == 0) =>
        {
            JobState::Queued
        }
        collector_app::ImportPhase::Staging
        | collector_app::ImportPhase::Analyzing
        | collector_app::ImportPhase::AwaitingReview
        | collector_app::ImportPhase::Publishing => JobState::Running,
        collector_app::ImportPhase::Published => JobState::Completed,
        collector_app::ImportPhase::Cancelled => JobState::Cancelled,
    };
    Ok(Upload {
        id: JobId(import.id.0),
        user_id,
        item_id,
        expected_revision,
        representation_id: import.representation_id,
        capture_id: import.capture_id,
        offsets: import
            .files
            .iter()
            .map(|file| file.received_bytes.0)
            .collect(),
        files: import
            .files
            .into_iter()
            .map(|file| UploadFile {
                visibility: Default::default(),
                name: file.name,
                bytes: file.bytes,
                sha256: file.digest.map(|digest| digest.hex),
            })
            .collect(),
        state,
    })
}

#[utoipa::path(post, path = "/api/v1/uploads", params(("Idempotency-Key" = String, Header)), request_body = NewUpload, responses((status = 200, body = Upload), (status = 409)))]
pub(crate) async fn create_upload(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Json(input): Json<NewUpload>,
) -> ApiResult<Json<collector_store::Upload>> {
    let context = command_context(&headers)?;
    let user_id = actor.user_id;
    Ok(Json(compatibility_upload(
        user_id,
        blocking(move || {
            state.service.create_provisional_import(
                &actor,
                CreateImportCommand {
                    collection_id: state
                        .service
                        .item_presented(&actor, input.item_id)?
                        .collection_id,
                    source: ImportSourceSummary {
                        kind: ImportSourceKind::Browser,
                        label: None,
                        package_name: "legacy-browser-upload".into(),
                    },
                    files: input.files,
                    association: CaptureAssociation {
                        item_id: Some(input.item_id),
                        ..Default::default()
                    },
                    expected_item_revision: Some(input.expected_revision),
                },
                &context,
            )
        })
        .await?,
    )?))
}
#[utoipa::path(get, path = "/api/v1/uploads/{id}", params(("id" = JobId, Path)), responses((status = 200, body = Upload), (status = 403), (status = 404)))]
pub(crate) async fn upload(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<JobId>,
) -> ApiResult<Json<collector_store::Upload>> {
    let user_id = actor.user_id;
    Ok(Json(
        blocking(
            move || match state.service.provisional_import(&actor, ImportId(id.0)) {
                Ok(import) => compatibility_upload(user_id, import),
                Err(Error::NotFound) => state.service.upload(&actor, id),
                Err(error) => Err(error),
            },
        )
        .await?,
    ))
}
#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct Offset {
    offset: u64,
}
#[utoipa::path(put, path = "/api/v1/uploads/{id}/files/{index}", params(("id" = JobId, Path), ("index" = usize, Path), ("offset" = u64, Query)), request_body(content = String, content_type = "application/octet-stream"), responses((status = 200, body = Upload), (status = 409), (status = 413)))]
pub(crate) async fn chunk(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path((id, index)): Path<(JobId, usize)>,
    Query(query): Query<Offset>,
    body: axum::body::Bytes,
) -> ApiResult<Json<collector_store::Upload>> {
    let user_id = actor.user_id;
    Ok(Json(
        blocking(move || {
            match state.service.stage_provisional_import_chunk(
                &actor,
                ImportId(id.0),
                index,
                query.offset,
                &body,
            ) {
                Ok(import) => compatibility_upload(user_id, import),
                Err(Error::NotFound) => {
                    state
                        .service
                        .upload_chunk(&actor, id, index, query.offset, &body)
                }
                Err(error) => Err(error),
            }
        })
        .await?,
    ))
}
#[utoipa::path(delete, path = "/api/v1/uploads/{id}", params(("id" = JobId, Path), ("Idempotency-Key" = String, Header)), responses((status = 204), (status = 409)))]
pub(crate) async fn cancel_upload(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<JobId>,
) -> ApiResult<StatusCode> {
    let context = command_context(&headers)?;
    blocking(move || {
        match state
            .service
            .cancel_provisional_import(&actor, ImportId(id.0), &context)
        {
            Ok(_) => Ok(()),
            Err(Error::NotFound) => state.service.cancel_upload(&actor, id, &context),
            Err(error) => Err(error),
        }
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
#[utoipa::path(post, path = "/api/v1/uploads/{id}/commit", params(("id" = JobId, Path), ("Idempotency-Key" = String, Header)), responses((status = 202, body = serde_json::Value), (status = 409)))]
pub(crate) async fn commit_upload(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<JobId>,
) -> ApiResult<Response> {
    let context = command_context(&headers)?;
    let import_id = ImportId(id.0);
    let mut import = match state.service.provisional_import(&actor, import_id) {
        Ok(import) => import,
        Err(Error::NotFound) => {
            let job_id =
                blocking(move || state.service.enqueue_upload_commit(&actor, id, &context)).await?;
            return Ok((
                StatusCode::ACCEPTED,
                Json(serde_json::json!({"job_id":job_id})),
            )
                .into_response());
        }
        Err(error) => return Err(error.into()),
    };
    if import.phase == collector_app::ImportPhase::Analyzing {
        import = state.service.review_provisional_import(
            &actor,
            import_id,
            ReviewImportCommand {
                expected_revision: import.revision,
                identity: collector_app::ImportIdentityDecision::Unidentified,
                association: import.association,
                expected_item_revision: import.expected_item_revision,
            },
            &context,
        )?;
    }
    let _ = import;
    let job_id = blocking(move || {
        state
            .service
            .enqueue_import_publication(&actor, import_id, &context)
    })
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({"job_id":job_id})),
    )
        .into_response())
}
#[utoipa::path(post, path = "/api/v1/items/{id}/verify", params(("id" = ItemId, Path), ("Idempotency-Key" = String, Header)), responses((status = 202, body = serde_json::Value), (status = 409)))]
pub(crate) async fn verify(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
) -> ApiResult<Response> {
    let context = command_context(&headers)?;
    let job_id = blocking(move || {
        state
            .service
            .enqueue_integrity_verification(&actor, id, &context)
    })
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({"job_id":job_id})),
    )
        .into_response())
}
#[derive(Deserialize, utoipa::IntoParams)]
pub(crate) struct JobQuery {
    cursor: Option<JobId>,
    limit: Option<u16>,
}

#[utoipa::path(get, path = "/api/v1/jobs", params(JobQuery), responses((status = 200, body = Page<JobView>), (status = 401)))]
pub(crate) async fn jobs(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Query(query): Query<JobQuery>,
) -> ApiResult<Json<Page<JobView>>> {
    Ok(Json(
        blocking(move || state.service.job_page(&actor, query.cursor, query.limit)).await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/jobs/{id}", params(("id" = JobId, Path)), responses((status = 200, body = JobView), (status = 401), (status = 404)))]
pub(crate) async fn job(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<JobId>,
) -> ApiResult<Json<JobView>> {
    Ok(Json(blocking(move || state.service.job(&actor, id)).await?))
}

#[utoipa::path(post, path = "/api/v1/jobs/{id}/cancel", params(("id" = JobId, Path), ("Idempotency-Key" = String, Header)), responses((status = 200, body = JobView), (status = 401), (status = 404), (status = 409)))]
pub(crate) async fn cancel_job(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<JobId>,
) -> ApiResult<Json<JobView>> {
    let context = command_context(&headers)?;
    blocking({
        let state = state.clone();
        let actor = actor.clone();
        move || state.service.cancel_job(&actor, id, &context)
    })
    .await?;
    Ok(Json(blocking(move || state.service.job(&actor, id)).await?))
}

#[utoipa::path(post, path = "/api/v1/jobs/{id}/retry", params(("id" = JobId, Path), ("Idempotency-Key" = String, Header)), responses((status = 202, body = JobView), (status = 401), (status = 404), (status = 409)))]
pub(crate) async fn retry_job(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<JobId>,
) -> ApiResult<Response> {
    let context = command_context(&headers)?;
    blocking({
        let state = state.clone();
        let actor = actor.clone();
        move || state.service.retry_job(&actor, id, &context)
    })
    .await?;
    let view = blocking(move || state.service.job(&actor, id)).await?;
    Ok((StatusCode::ACCEPTED, Json(view)).into_response())
}

#[utoipa::path(post, path = "/api/v1/jobs/{id}/dismiss", params(("id" = JobId, Path), ("Idempotency-Key" = String, Header)), responses((status = 200, body = JobView), (status = 401), (status = 404), (status = 409)))]
pub(crate) async fn dismiss_job(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<JobId>,
) -> ApiResult<Json<JobView>> {
    let context = command_context(&headers)?;
    blocking({
        let state = state.clone();
        let actor = actor.clone();
        move || state.service.dismiss_job(&actor, id, &context)
    })
    .await?;
    Ok(Json(blocking(move || state.service.job(&actor, id)).await?))
}
