use crate::routes::*;
use crate::*;

/// What the server's configuration file sets, for the read-only "Server
/// file settings" block in Settings. Built once at start from the file, so
/// it shows what the running server uses; editing the file needs a restart.
/// It never holds a secret: the AcoustID key and the MusicBrainz contact
/// address are reported only as set or not set.
#[derive(Clone, Debug, Default, serde::Serialize, utoipa::ToSchema)]
pub struct ServerFileSettings {
    /// The configuration file the server started from.
    pub path: String,
    pub archive: String,
    pub state: String,
    pub multi_user: bool,
    pub listeners: Vec<ListenerSetting>,
    pub allowed_origins: Vec<String>,
    /// Addresses given to apps when they connect.
    pub endpoints: Vec<String>,
    /// Names put in the certificate when `setup` made it.
    pub tls_names: Vec<String>,
    pub authentication_origin: Option<String>,
    pub exposure: Exposure,
    /// The file's starting value; Settings → Network can override it.
    pub remote_media_allowed: bool,
    /// The separate HTTPS audio address, when one is set.
    pub remote_media_address: Option<String>,
    pub encoders: Vec<EncoderSetting>,
    /// The file's worker limits; Settings → Performance can override them.
    pub jobs: collector_app::JobSettings,
    pub audio_cache: AudioCacheFileSetting,
    pub backup_reminder: Option<BackupReminderFileSetting>,
    pub inboxes: Vec<InboxSetting>,
    pub musicbrainz_contact_set: bool,
    pub acoustid_key_set: bool,
    pub discogs_token_set: bool,
    /// Game catalog files named in `[dat_sources]`.
    pub catalog_files: usize,
}
#[derive(Clone, Debug, serde::Serialize, utoipa::ToSchema)]
pub struct ListenerSetting {
    /// The option's name in the file, such as `private_bind`.
    pub option: String,
    pub address: String,
    /// What the listener serves. Private and public come from the listener
    /// itself, never from the address a request came from.
    pub access: ListenerAccess,
}
#[derive(Clone, Copy, Debug, serde::Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ListenerAccess {
    Private,
    Public,
    Playback,
}
#[derive(Clone, Debug, serde::Serialize, utoipa::ToSchema)]
pub struct EncoderSetting {
    /// `ffmpeg`.
    pub tool: String,
    pub path: Option<String>,
    pub state: EncoderState,
    pub version: Option<String>,
}
#[derive(Clone, Copy, Debug, serde::Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EncoderState {
    /// Not in the file.
    NotSet,
    /// Checked at start and working.
    Found,
    /// In the file, but it did not run at start.
    Unavailable,
    /// Used as named, without a check at start.
    NotChecked,
}
#[derive(Clone, Debug, serde::Serialize, utoipa::ToSchema)]
pub struct AudioCacheFileSetting {
    pub path: String,
    pub max_bytes: u64,
    pub tracks_ahead: u8,
}
impl Default for AudioCacheFileSetting {
    fn default() -> Self {
        let policy = collector_app::AudioCachePolicy::default();
        Self {
            path: String::new(),
            max_bytes: policy.max_bytes,
            tracks_ahead: policy.tracks_ahead,
        }
    }
}
#[derive(Clone, Debug, serde::Serialize, utoipa::ToSchema)]
pub struct BackupReminderFileSetting {
    pub after_days: u16,
    pub externally_managed: bool,
}
#[derive(Clone, Debug, serde::Serialize, utoipa::ToSchema)]
pub struct InboxSetting {
    pub name: String,
    pub path: String,
}

#[derive(serde::Serialize, utoipa::ToSchema)]
pub(crate) struct ServerSettingsView {
    default_user_id: UserId,
    current_user_id: UserId,
    exposure: Exposure,
    multi_user: bool,
    server_id: ServerId,
    /// Which listener this request came in on: `Private` or `Public`.
    ingress: String,
    backup_reminder: Option<collector_app::BackupReminder>,
    /// Enabled accounts that are server administrators. The last one can
    /// be neither disabled nor demoted.
    enabled_administrators: u64,
    file: ServerFileSettings,
}
#[utoipa::path(get, path = "/api/v1/admin/settings", responses((status = 200, body = ServerSettingsView), (status = 403)))]
pub(crate) async fn settings(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
) -> ApiResult<Json<ServerSettingsView>> {
    let user_id = actor.user_id;
    let service = state.service.clone();
    let backup_reminder = state.backup_reminder.clone();
    let (default_user_id, enabled_administrators, reminder) = blocking(move || {
        let default_user_id = service.default_user_id(&actor)?;
        let enabled_administrators = service.enabled_administrators(&actor)?;
        let reminder = backup_reminder
            .as_ref()
            .map(|settings| service.backup_reminder(&actor, settings))
            .transpose()?;
        Ok((default_user_id, enabled_administrators, reminder))
    })
    .await?;

    Ok(Json(ServerSettingsView {
        default_user_id,
        current_user_id: user_id,
        exposure: state.exposure,
        multi_user: state.multi_user,
        server_id: state.pairing.server_id,
        ingress: format!("{:?}", state.ingress),
        backup_reminder: reminder,
        enabled_administrators,
        file: state.file_settings.as_ref().clone(),
    }))
}

#[utoipa::path(get, path = "/api/v1/admin/catalog-sources", responses((status = 200, body = Vec<CatalogSourceView>), (status = 403)))]
pub(crate) async fn catalog_sources(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
) -> ApiResult<Json<Vec<CatalogSourceView>>> {
    state.service.require_administrator(&actor)?;
    Ok(Json(state.catalog_sources.as_ref().clone()))
}

#[derive(Deserialize)]
pub(crate) struct SnapshotPageQuery {
    cursor: Option<String>,
    limit: Option<u16>,
}

#[utoipa::path(get, path = "/api/v1/collections/{id}/catalog-snapshots", params(("id" = CollectionId, Path), ("cursor" = Option<String>, Query), ("limit" = Option<u16>, Query)), responses((status = 200, body = Page<CatalogSnapshotStatus>), (status = 400), (status = 403)))]
pub(crate) async fn curation_catalog_snapshots(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<CollectionId>,
    Query(query): Query<SnapshotPageQuery>,
) -> ApiResult<Json<Page<CatalogSnapshotStatus>>> {
    let after = query
        .cursor
        .map(|value| value.parse())
        .transpose()
        .map_err(|_| Error::Invalid("invalid snapshot cursor".into()))?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .curation_catalog_snapshots(&actor, id, after, query.limit.unwrap_or(50))
        })
        .await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/admin/collections/{id}/catalog-snapshots", params(("id" = CollectionId, Path), ("cursor" = Option<String>, Query), ("limit" = Option<u16>, Query)), responses((status = 200, body = Page<CatalogSnapshotStatus>), (status = 400), (status = 403)))]
pub(crate) async fn catalog_snapshots(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<CollectionId>,
    Query(query): Query<SnapshotPageQuery>,
) -> ApiResult<Json<Page<CatalogSnapshotStatus>>> {
    let after = query
        .cursor
        .map(|value| value.parse())
        .transpose()
        .map_err(|_| Error::Invalid("invalid snapshot cursor".into()))?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .catalog_snapshots(&actor, id, after, query.limit.unwrap_or(50))
        })
        .await?,
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CatalogImportRequest {
    source: String,
}

#[utoipa::path(post, path = "/api/v1/admin/collections/{id}/catalog-snapshots", params(("id" = CollectionId, Path), ("Idempotency-Key" = String, Header)), request_body = CatalogImportRequest, responses((status = 202, body = serde_json::Value), (status = 400), (status = 403), (status = 409)))]
pub(crate) async fn import_catalog_snapshot(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<CollectionId>,
    Json(input): Json<CatalogImportRequest>,
) -> ApiResult<Response> {
    let context = command_context(&headers)?;
    let job_id = blocking(move || {
        state.service.import_catalog_snapshot(
            &actor,
            ImportCatalogSnapshotCommand {
                collection_id: id,
                provider: ModuleId(collector_providers::LOCAL_DAT_PROVIDER_ID.into()),
                source: input.source,
            },
            &context,
        )
    })
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({"job_id":job_id})),
    )
        .into_response())
}

#[utoipa::path(post, path = "/api/v1/admin/collections/{id}/catalog-upload", params(("id" = CollectionId, Path), ("Idempotency-Key" = String, Header), collector_app::DatUploadMetadata), request_body(content = String, content_type = "application/octet-stream"), responses((status = 202, body = serde_json::Value), (status = 400), (status = 403), (status = 409), (status = 413)))]
pub(crate) async fn upload_catalog_snapshot(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<CollectionId>,
    Query(metadata): Query<collector_app::DatUploadMetadata>,
    request: Request,
) -> ApiResult<Response> {
    let context = command_context(&headers)?;
    {
        let service = state.service.clone();
        let actor = actor.clone();
        let metadata = metadata.clone();
        blocking(move || service.validate_dat_upload(&actor, id, &metadata)).await?;
    }
    let _slot = state
        .catalog_upload_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            Error::Unavailable("Another DAT upload is in progress; try again shortly.".into())
        })?;
    let bytes = match dat_body(request.into_body(), collector_app::MAX_DAT_UPLOAD_BYTES).await {
        Ok(bytes) => bytes,
        Err(error) => return Ok(error.into_response()),
    };
    let job_id = blocking(move || {
        state
            .service
            .upload_dat_catalog(&actor, id, metadata, &bytes, &context)
    })
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({"job_id":job_id})),
    )
        .into_response())
}

#[utoipa::path(post, path = "/api/v1/items/{id}/identify-game", params(("id" = ItemId, Path), ("Idempotency-Key" = String, Header)), responses((status = 202, body = Vec<JobId>), (status = 403), (status = 409)))]
pub(crate) async fn identify_game_entry(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
) -> ApiResult<(StatusCode, Json<Vec<JobId>>)> {
    let context = command_context(&headers)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(blocking(move || state.service.identify_game_entry(&actor, id, &context)).await?),
    ))
}

/// Browser batch of binary DAT/ZIP uploads; parsing uses bounded multipart chunks.
#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(crate) struct CatalogUploadForm {
    #[schema(value_type=Vec<String>, format=Binary)]
    files: Vec<String>,
}

#[utoipa::path(post, path = "/api/v1/admin/collections/{id}/catalog-upload/inspect", params(("id" = CollectionId, Path)), request_body(content = CatalogUploadForm, content_type = "multipart/form-data"), responses((status = 200, body = collector_app::CatalogUploadPreview), (status = 400), (status = 403), (status = 413)))]
pub(crate) async fn inspect_catalog_upload(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<CollectionId>,
    request: Request,
) -> ApiResult<Json<collector_app::CatalogUploadPreview>> {
    let service = state.service.clone();
    let authorized = actor.clone();
    blocking(move || service.authorize_game_catalog_upload(&authorized, id)).await?;
    let _slot = state
        .catalog_upload_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| Error::Unavailable("Other catalog uploads are in progress".into()))?;
    let multipart = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("multipart/form-data"));
    let mut files = vec![];
    if multipart {
        let mut form = Multipart::from_request(request, &state)
            .await
            .map_err(|_| Error::Invalid("Invalid catalog batch".into()))?;
        let mut total = 0usize;
        while let Some(mut field) = form
            .next_field()
            .await
            .map_err(|_| Error::Invalid("Invalid catalog batch field".into()))?
        {
            if files.len() >= 128 {
                return Err(Error::Invalid("Batch exceeds 128 uploaded files".into()).into());
            }
            let name = field.file_name().unwrap_or("Uploaded DAT").to_owned();
            let mut data = Vec::new();
            while let Some(chunk) = field
                .chunk()
                .await
                .map_err(|_| Error::Invalid("Catalog upload read failed".into()))?
            {
                total = total.checked_add(chunk.len()).ok_or(Error::Conflict)?;
                if data.len() + chunk.len() > collector_app::MAX_DAT_UPLOAD_BYTES
                    || total > 512 * 1024 * 1024
                {
                    return Err(Error::Invalid("Upload too large".into()).into());
                }
                data.extend_from_slice(&chunk);
            }
            files.push((name, data));
        }
    } else {
        let bytes = axum::body::to_bytes(request.into_body(), collector_app::MAX_DAT_UPLOAD_BYTES)
            .await
            .map_err(|_| Error::Invalid("Upload files up to 64 MiB each".into()))?;
        files.push(("Uploaded DAT".into(), bytes.to_vec()));
    }
    Ok(Json(
        blocking(move || {
            let _slot = _slot;
            state.service.inspect_catalog_batch(&actor, id, files)
        })
        .await?,
    ))
}
#[utoipa::path(post, path = "/api/v1/admin/collections/{id}/catalog-upload/accept", params(("id" = CollectionId, Path), ("Idempotency-Key" = String, Header)), request_body = collector_app::UploadedDatCatalog, responses((status = 202, body = serde_json::Value), (status = 400), (status = 403)))]
pub(crate) async fn accept_catalog_upload(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<CollectionId>,
    Json(upload): Json<collector_app::UploadedDatCatalog>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    let context = command_context(&headers)?;
    let job = blocking(move || {
        state
            .service
            .import_uploaded_catalog(&actor, id, upload, &context)
    })
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({"job_id":job})),
    ))
}

#[utoipa::path(put, path = "/api/v1/admin/collections/{id}/catalog-snapshots/{snapshot_id}/active", params(("id" = CollectionId, Path), ("snapshot_id" = SnapshotId, Path), ("Idempotency-Key" = String, Header)), request_body = ActivateCatalogSnapshotCommand, responses((status = 200, body = CatalogSnapshotStatus), (status = 400), (status = 403), (status = 404), (status = 409)))]
pub(crate) async fn activate_catalog_snapshot(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((id, snapshot_id)): Path<(CollectionId, SnapshotId)>,
    Json(input): Json<ActivateCatalogSnapshotCommand>,
) -> ApiResult<Json<CatalogSnapshotStatus>> {
    if input.snapshot_id != snapshot_id {
        return Err(Error::Invalid("snapshot path and body identities differ".into()).into());
    }
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .activate_catalog_snapshot(&actor, id, snapshot_id, &context)
        })
        .await?,
    ))
}
#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct NewUser {
    username: String,
    password: String,
    #[serde(default)]
    administrator: bool,
}
#[utoipa::path(post, path = "/api/v1/admin/users", params(("Idempotency-Key" = String, Header)), request_body = NewUser, responses((status = 200, body = serde_json::Value), (status = 400, description = "Account creation is disabled in single-user mode"), (status = 403), (status = 409)))]
pub(crate) async fn create_user(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
    headers: HeaderMap,
    Json(input): Json<NewUser>,
) -> ApiResult<Json<serde_json::Value>> {
    let context = command_context(&headers)?;
    let id = blocking(move || {
        state.service.create_user(
            &actor,
            &input.username,
            &input.password,
            input.administrator,
            state.multi_user,
            &context,
        )
    })
    .await?;
    Ok(Json(serde_json::json!({"user_id":id})))
}
#[derive(Deserialize, utoipa::IntoParams)]
pub(crate) struct AccountsQuery {
    search: Option<String>,
    cursor: Option<String>,
    limit: Option<u16>,
}

#[utoipa::path(get, path = "/api/v1/admin/users", params(AccountsQuery), responses((status = 200, body = Page<AccountView>), (status = 401), (status = 403)))]
pub(crate) async fn list_users(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
    Query(query): Query<AccountsQuery>,
) -> ApiResult<Json<Page<AccountView>>> {
    Ok(Json(
        blocking(move || {
            state.service.accounts(
                &actor,
                query.search.as_deref().unwrap_or(""),
                query.cursor.as_deref(),
                query.limit.unwrap_or(50),
            )
        })
        .await?,
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct AccountChange {
    expected_revision: Revision,
    display_name: String,
    enabled: bool,
    administrator: bool,
}

#[utoipa::path(put, path = "/api/v1/admin/users/{id}", params(("id" = UserId, Path), ("Idempotency-Key" = String, Header)), request_body = AccountChange, responses((status = 200, body = AccountView), (status = 401), (status = 403), (status = 409)))]
pub(crate) async fn update_user(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
    headers: HeaderMap,
    Path(id): Path<UserId>,
    Json(input): Json<AccountChange>,
) -> ApiResult<Json<AccountView>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state.service.update_account(
                &actor,
                AccountUpdate {
                    user: id,
                    expected_revision: input.expected_revision,
                    display_name: input.display_name,
                    enabled: input.enabled,
                    administrator: input.administrator,
                },
                &context,
            )
        })
        .await?,
    ))
}

/// Every collection one account has a role in, with that role.
/// Server administrators only.
#[utoipa::path(get, path = "/api/v1/admin/users/{id}/access", params(("id" = UserId, Path)), responses((status = 200, body = collector_app::AccountAccess), (status = 401), (status = 403), (status = 404)))]
pub(crate) async fn account_access(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<UserId>,
) -> ApiResult<Json<collector_app::AccountAccess>> {
    let administration = administration_reachable(&state);
    Ok(Json(
        blocking(move || state.service.account_access(&actor, id, administration)).await?,
    ))
}

/// Change or remove one account's role in one or more collections it
/// already has access to. Every change is made, or none is: a refusal for
/// one collection (`last_owner`, `revision_conflict`) changes nothing.
#[utoipa::path(put, path = "/api/v1/admin/users/{id}/access", params(("id" = UserId, Path), ("Idempotency-Key" = String, Header)), request_body = collector_app::ChangeAccountAccess, responses((status = 200, body = collector_app::AccountAccess), (status = 400), (status = 401), (status = 403), (status = 404), (status = 409)))]
pub(crate) async fn change_account_access(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
    headers: HeaderMap,
    Path(id): Path<UserId>,
    Json(input): Json<collector_app::ChangeAccountAccess>,
) -> ApiResult<Json<collector_app::AccountAccess>> {
    let context = command_context(&headers)?;
    let administration = administration_reachable(&state);
    Ok(Json(
        blocking(move || {
            state
                .service
                .change_account_access(&actor, id, input, administration, &context)
        })
        .await?,
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct PasswordReset {
    expected_revision: Revision,
    password: String,
}

/// An administrator sets another account's password. That account is
/// signed out of every browser and app; its passkeys and recovery codes keep
/// working. Your own password is changed under /security/password instead.
#[utoipa::path(put, path = "/api/v1/admin/users/{id}/password", params(("id" = UserId, Path), ("Idempotency-Key" = String, Header)), request_body = PasswordReset, responses((status = 200, body = AccountView), (status = 400), (status = 401), (status = 403), (status = 404), (status = 409)))]
pub(crate) async fn reset_user_password(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
    headers: HeaderMap,
    Path(id): Path<UserId>,
    Json(input): Json<PasswordReset>,
) -> ApiResult<Json<AccountView>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state.service.reset_account_password(
                &actor,
                id,
                input.expected_revision,
                &input.password,
                &context,
            )
        })
        .await?,
    ))
}

#[utoipa::path(put, path = "/api/v1/admin/default-user/{id}", params(("id" = UserId, Path), ("Idempotency-Key" = String, Header)), responses((status = 204), (status = 401), (status = 403), (status = 409)))]
pub(crate) async fn reassign_default_user(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
    headers: HeaderMap,
    Path(id): Path<UserId>,
) -> ApiResult<StatusCode> {
    let context = command_context(&headers)?;
    blocking(move || state.service.reassign_default(&actor, id, &context)).await?;
    Ok(StatusCode::NO_CONTENT)
}
#[utoipa::path(post, path = "/api/v1/admin/collections", params(("Idempotency-Key" = String, Header)), request_body = CreateCollectionCommand, responses((status = 200, body = Collection), (status = 403), (status = 409)))]
pub(crate) async fn create_collection(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
    headers: HeaderMap,
    Json(input): Json<CreateCollectionCommand>,
) -> ApiResult<Json<Collection>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || state.service.create_collection(&actor, input, &context)).await?,
    ))
}

/// Whether administration pages and APIs are served on the listener this
/// request arrived on. Administrators may also manage collections they hold
/// no role in only there.
pub(crate) fn administration_reachable(state: &AppState) -> bool {
    state
        .exposure
        .allows(state.ingress, Surface::Administration)
}

#[utoipa::path(get, path = "/api/v1/managed-collections", responses((status = 200, body = collector_app::ManagedCollections), (status = 401)))]
pub(crate) async fn managed_collections(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
) -> ApiResult<Json<collector_app::ManagedCollections>> {
    let administration = administration_reachable(&state);
    Ok(Json(
        blocking(move || state.service.managed_collections(&actor, administration)).await?,
    ))
}

#[utoipa::path(put, path = "/api/v1/collections/{id}/name", params(("id" = CollectionId, Path), ("Idempotency-Key" = String, Header)), request_body = collector_app::RenameCollectionCommand, responses((status = 200, body = collector_app::ManagedCollection), (status = 400), (status = 401), (status = 403), (status = 404), (status = 409)))]
pub(crate) async fn rename_collection(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<CollectionId>,
    Json(input): Json<collector_app::RenameCollectionCommand>,
) -> ApiResult<Json<collector_app::ManagedCollection>> {
    let context = command_context(&headers)?;
    let administration = administration_reachable(&state);
    Ok(Json(
        blocking(move || {
            state
                .service
                .rename_collection(&actor, id, input, administration, &context)
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/collections/{id}/delete", params(("id" = CollectionId, Path)), request_body = collector_app::DeleteCollectionCommand, responses((status = 200, body = collector_app::CollectionDeletionResult), (status = 400), (status = 401), (status = 403), (status = 404), (status = 409)))]
pub(crate) async fn delete_collection(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
    Path(id): Path<CollectionId>,
    Json(input): Json<collector_app::DeleteCollectionCommand>,
) -> ApiResult<Json<collector_app::CollectionDeletionResult>> {
    let administration = administration_reachable(&state);
    Ok(Json(
        blocking(move || {
            state
                .service
                .delete_collection(&actor, id, input, administration)
        })
        .await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/collections/{id}/deletion", params(("id" = CollectionId, Path)), responses((status = 200, body = collector_app::CollectionDeletionPreview), (status = 401), (status = 403), (status = 404)))]
pub(crate) async fn collection_deletion_preview(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<CollectionId>,
) -> ApiResult<Json<collector_app::CollectionDeletionPreview>> {
    let administration = administration_reachable(&state);
    Ok(Json(
        blocking(move || {
            state
                .service
                .collection_deletion_preview(&actor, id, administration)
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/collections/{id}/work/cancel", params(("id" = CollectionId, Path), ("Idempotency-Key" = String, Header)), request_body = collector_app::CancelCollectionWorkCommand, responses((status = 200, body = collector_app::CollectionDeletionPreview), (status = 400), (status = 401), (status = 403), (status = 404), (status = 409)))]
pub(crate) async fn cancel_collection_work(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<CollectionId>,
    Json(input): Json<collector_app::CancelCollectionWorkCommand>,
) -> ApiResult<Json<collector_app::CollectionDeletionPreview>> {
    let context = command_context(&headers)?;
    let administration = administration_reachable(&state);
    Ok(Json(
        blocking(move || {
            state
                .service
                .cancel_collection_work(&actor, id, input, administration, &context)
        })
        .await?,
    ))
}
#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct Grant {
    collection_id: CollectionId,
    user_id: UserId,
    role: Role,
}
#[utoipa::path(post, path = "/api/v1/admin/grants", params(("Idempotency-Key" = String, Header)), request_body = Grant, responses((status = 204), (status = 403), (status = 409)))]
pub(crate) async fn grant(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
    headers: HeaderMap,
    Json(input): Json<Grant>,
) -> ApiResult<StatusCode> {
    let context = command_context(&headers)?;
    blocking(move || {
        state.service.grant(
            &actor,
            input.collection_id,
            input.user_id,
            input.role,
            &context,
        )
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, utoipa::IntoParams)]
pub(crate) struct GrantsQuery {
    search: Option<String>,
    cursor: Option<String>,
    limit: Option<u16>,
}

#[utoipa::path(get, path = "/api/v1/collections/{id}/grants", params(("id" = CollectionId, Path), GrantsQuery), responses((status = 200, body = Page<GrantView>), (status = 401), (status = 403)))]
pub(crate) async fn collection_grants(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<CollectionId>,
    Query(query): Query<GrantsQuery>,
) -> ApiResult<Json<Page<GrantView>>> {
    Ok(Json(
        blocking(move || {
            state.service.grants(
                &actor,
                id,
                query.search.as_deref().unwrap_or(""),
                query.cursor.as_deref(),
                query.limit.unwrap_or(50),
            )
        })
        .await?,
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct GrantChange {
    expected_revision: Revision,
    role: Role,
}

#[utoipa::path(get, path = "/api/v1/collections/{id}/grants/{username}", params(("id" = CollectionId, Path), ("username" = String, Path)), responses((status = 200, body = Option<GrantView>), (status = 401), (status = 403), (status = 404)))]
pub(crate) async fn get_collection_grant(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path((id, username)): Path<(CollectionId, String)>,
) -> ApiResult<Json<Option<GrantView>>> {
    Ok(Json(
        blocking(move || state.service.grant_for_username(&actor, id, &username)).await?,
    ))
}

#[utoipa::path(put, path = "/api/v1/collections/{id}/grants/{username}", params(("id" = CollectionId, Path), ("username" = String, Path), ("Idempotency-Key" = String, Header)), request_body = GrantChange, responses((status = 200, body = GrantView), (status = 401), (status = 403), (status = 409)))]
pub(crate) async fn set_collection_grant(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
    headers: HeaderMap,
    Path((id, username)): Path<(CollectionId, String)>,
    Json(input): Json<GrantChange>,
) -> ApiResult<Json<GrantView>> {
    let context = command_context(&headers)?;
    let grant = blocking(move || {
        state.service.set_grant(
            &actor,
            id,
            &username,
            input.expected_revision,
            Some(input.role),
            &context,
        )
    })
    .await?
    .ok_or(Error::Storage("grant update returned no record".into()))?;
    Ok(Json(grant))
}

#[utoipa::path(delete, path = "/api/v1/collections/{id}/grants/{username}", params(("id" = CollectionId, Path), ("username" = String, Path), ExpectedRevision, ("Idempotency-Key" = String, Header)), responses((status = 204), (status = 401), (status = 403), (status = 409)))]
pub(crate) async fn remove_collection_grant(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
    headers: HeaderMap,
    Path((id, username)): Path<(CollectionId, String)>,
    Query(query): Query<ExpectedRevision>,
) -> ApiResult<StatusCode> {
    let context = command_context(&headers)?;
    blocking(move || {
        state.service.set_grant(
            &actor,
            id,
            &username,
            query.expected_revision,
            None,
            &context,
        )
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
#[utoipa::path(post, path = "/api/v1/admin/reindex", params(("Idempotency-Key" = String, Header)), responses((status = 204), (status = 403), (status = 409)))]
pub(crate) async fn reindex(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
    headers: HeaderMap,
) -> ApiResult<StatusCode> {
    let context = command_context(&headers)?;
    blocking(move || state.service.reindex(&actor, &context)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(get, path = "/api/v1/admin/inboxes", responses((status = 200, body = Vec<String>), (status = 403)))]
pub(crate) async fn inboxes(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
) -> ApiResult<Json<Vec<String>>> {
    state.service.require_administrator(&actor)?;
    Ok(Json(state.inboxes.keys().cloned().collect()))
}
#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct InboxImport {
    item_id: ItemId,
    expected_revision: Revision,
    package: String,
}
#[utoipa::path(post, path = "/api/v1/admin/inboxes/{name}/import", params(("name" = String, Path), ("Idempotency-Key" = String, Header)), request_body = InboxImport, responses((status = 202, body = serde_json::Value), (status = 403), (status = 409)))]
pub(crate) async fn import_inbox(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(name): Path<String>,
    Json(input): Json<InboxImport>,
) -> ApiResult<Response> {
    let context = command_context(&headers)?;
    state
        .service
        .authorize_import(&actor, input.item_id, input.expected_revision)?;
    if input.package.is_empty()
        || input.package.contains(['/', '\\'])
        || matches!(input.package.as_str(), "." | "..")
        || collector_app::is_intake_housekeeping(&input.package, true)
    {
        return Err(Error::Invalid("select a direct inbox file or directory".into()).into());
    }
    let root = state.inboxes.get(&name).ok_or(Error::NotFound)?.clone();
    let source = root.join(&input.package);
    let source = blocking(move || {
        let root = std::fs::canonicalize(root).map_err(|e| Error::Storage(e.to_string()))?;
        let path = std::fs::canonicalize(&source).map_err(|e| Error::Storage(e.to_string()))?;
        if !path.starts_with(root)
            || std::fs::symlink_metadata(source)
                .map_err(|e| Error::Storage(e.to_string()))?
                .file_type()
                .is_symlink()
        {
            return Err(Error::Forbidden);
        }
        Ok(path)
    })
    .await?;
    let files = {
        let source = source.clone();
        blocking(move || Store::inventory_directory(&source)).await?
    };
    let collection_id = state
        .service
        .item_presented(&actor, input.item_id)?
        .collection_id;
    let import = state.service.create_provisional_import(
        &actor,
        CreateImportCommand {
            collection_id,
            source: ImportSourceSummary {
                kind: ImportSourceKind::Inbox,
                label: Some(name),
                package_name: input.package,
            },
            files,
            association: CaptureAssociation {
                item_id: Some(input.item_id),
                ..Default::default()
            },
            expected_item_revision: Some(input.expected_revision),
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
        Json(serde_json::json!({"import_id":import.id,"job_id":job_id})),
    )
        .into_response())
}

#[utoipa::path(get,path="/api/v1/work",params(WorkQuery),responses((status=200,body=Page<WorkEntry>),(status=403),(status=422)))]
pub(crate) async fn work_history(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Query(query): Query<WorkQuery>,
) -> ApiResult<Json<Page<WorkEntry>>> {
    Ok(Json(
        blocking(move || state.service.work_history(&actor, query)).await?,
    ))
}
#[utoipa::path(post,path="/api/v1/work/entry",request_body=WorkTarget,responses((status=200,body=WorkEntry),(status=403),(status=404)))]
pub(crate) async fn work_history_entry(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Json(target): Json<WorkTarget>,
) -> ApiResult<Json<WorkEntry>> {
    Ok(Json(
        blocking(move || state.service.work_history_entry(&actor, &target)).await?,
    ))
}
#[utoipa::path(post,path="/api/v1/work",request_body=WorkHistoryCommand,params(("Idempotency-Key"=String,Header)),responses((status=204),(status=403),(status=409),(status=422)))]
pub(crate) async fn change_work_history(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Json(command): Json<WorkHistoryCommand>,
) -> ApiResult<StatusCode> {
    let context = command_context(&headers)?;
    blocking(move || state.service.change_work_history(&actor, command, &context)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(post,path="/api/v1/work/jobs",request_body=WorkJobsQuery,responses((status=200,body=Page<WorkJobView>),(status=403),(status=404)))]
pub(crate) async fn work_jobs(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Json(query): Json<WorkJobsQuery>,
) -> ApiResult<Json<Page<WorkJobView>>> {
    Ok(Json(
        blocking(move || state.service.work_jobs(&actor, query)).await?,
    ))
}

#[utoipa::path(get,path="/api/v1/collections/{collection}/lists",params(("collection"=CollectionId,Path),("search"=Option<String>,Query),("cursor"=Option<CollectionListId>,Query),("limit"=Option<u16>,Query)),responses((status=200,body=Page<collector_app::CollectionListSummary>),(status=403)))]
pub(crate) async fn collection_lists(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(collection): Path<CollectionId>,
    Query(query): Query<collector_app::CollectionListsQuery>,
) -> ApiResult<Json<Page<collector_app::CollectionListSummary>>> {
    Ok(Json(
        blocking(move || state.service.collection_lists(&actor, collection, query)).await?,
    ))
}
#[utoipa::path(get,path="/api/v1/collections/{collection}/lists/{list}",params(("collection"=CollectionId,Path),("list"=CollectionListId,Path),("cursor"=Option<String>,Query),("limit"=Option<u16>,Query)),responses((status=200,body=collector_app::CollectionListView),(status=403),(status=404),(status=409)))]
pub(crate) async fn collection_list_view(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path((collection, list)): Path<(CollectionId, CollectionListId)>,
    Query(query): Query<collector_app::ListEntriesQuery>,
) -> ApiResult<Json<collector_app::CollectionListView>> {
    Ok(Json(
        blocking(move || {
            let downloads_allowed = state.direct_media
                || state
                    .service
                    .audio_connection_policy(state.remote_media_allowed)?
                    .remote_media_allowed;
            let mut view = state
                .service
                .collection_list_view(&actor, collection, list, query)?;
            if !downloads_allowed {
                for entry in &mut view.entries.items {
                    if let Some(audio) = entry.audio.as_mut() {
                        audio.can_export_flac = false;
                    }
                }
            }
            Ok(view)
        })
        .await?,
    ))
}
#[utoipa::path(post,path="/api/v1/collections/{collection}/lists",params(("collection"=CollectionId,Path),("Idempotency-Key"=String,Header)),request_body=collector_app::CreateCollectionList,responses((status=200,body=collector_app::CollectionListSummary),(status=400),(status=403),(status=409)))]
pub(crate) async fn create_collection_list(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(collection): Path<CollectionId>,
    Json(command): Json<collector_app::CreateCollectionList>,
) -> ApiResult<Json<collector_app::CollectionListSummary>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .create_collection_list(&actor, collection, command, &context)
        })
        .await?,
    ))
}
#[utoipa::path(put,path="/api/v1/collections/{collection}/lists/{list}",params(("collection"=CollectionId,Path),("list"=CollectionListId,Path),("Idempotency-Key"=String,Header)),request_body=collector_app::UpdateCollectionList,responses((status=200,body=collector_app::CollectionListSummary),(status=400),(status=403),(status=404),(status=409)))]
pub(crate) async fn update_collection_list(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((collection, list)): Path<(CollectionId, CollectionListId)>,
    Json(command): Json<collector_app::UpdateCollectionList>,
) -> ApiResult<Json<collector_app::CollectionListSummary>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .update_collection_list(&actor, collection, list, command, &context)
        })
        .await?,
    ))
}

#[utoipa::path(put, path = "/api/v1/items/{item}/captures/{capture}/purchase", params(("item" = ItemId, Path), ("capture" = CaptureId, Path), ("Idempotency-Key" = String, Header)), request_body = collector_app::UpdateDigitalPurchase, responses((status = 200, body = collector_app::PresentedCapture), (status = 400), (status = 403), (status = 404), (status = 409)))]
pub(crate) async fn update_digital_purchase(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path((item, capture)): Path<(ItemId, CaptureId)>,
    Json(command): Json<collector_app::UpdateDigitalPurchase>,
) -> ApiResult<Json<collector_app::PresentedCapture>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .update_digital_purchase(&actor, item, capture, command, &context)
        })
        .await?,
    ))
}

pub(crate) fn same_upload_inventory(
    actual: &[collector_app::UploadFile],
    reviewed: &[collector_app::UploadFile],
) -> bool {
    let by_name = actual
        .iter()
        .map(|file| (file.name.as_str(), file))
        .collect::<std::collections::BTreeMap<_, _>>();
    actual.len() == reviewed.len()
        && reviewed.iter().all(|file| {
            by_name
                .get(file.name.as_str())
                .is_some_and(|actual| actual.bytes == file.bytes && actual.sha256 == file.sha256)
        })
}

#[utoipa::path(get, path="/api/v1/admin/audio-connection", responses((status=200,body=collector_app::AudioConnectionSettings),(status=403)))]
pub(crate) async fn audio_connection_settings(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
) -> ApiResult<Json<collector_app::AudioConnectionSettings>> {
    Ok(Json(
        blocking(move || {
            state
                .service
                .audio_connection_settings(&actor, state.remote_media_allowed)
        })
        .await?,
    ))
}
#[utoipa::path(put, path="/api/v1/admin/audio-connection", request_body=collector_app::UpdateAudioConnectionSettings, responses((status=200,body=collector_app::AudioConnectionSettings),(status=403),(status=409)))]
pub(crate) async fn update_audio_connection_settings(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Json(command): Json<collector_app::UpdateAudioConnectionSettings>,
) -> ApiResult<Json<collector_app::AudioConnectionSettings>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state.service.update_audio_connection_settings(
                &actor,
                state.remote_media_allowed,
                command,
                &context,
            )
        })
        .await?,
    ))
}

#[utoipa::path(get, path="/api/v1/admin/workers", responses((status=200,body=collector_app::WorkerSettings),(status=403)))]
pub(crate) async fn worker_settings(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
) -> ApiResult<Json<collector_app::WorkerSettings>> {
    Ok(Json(
        blocking(move || state.service.worker_settings(&actor)).await?,
    ))
}
#[utoipa::path(put, path="/api/v1/admin/workers", request_body=collector_app::UpdateWorkerSettings,responses((status=200,body=collector_app::WorkerSettings),(status=403),(status=409)))]
pub(crate) async fn update_worker_settings(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Json(command): Json<collector_app::UpdateWorkerSettings>,
) -> ApiResult<Json<collector_app::WorkerSettings>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .update_worker_settings(&actor, command, &context)
        })
        .await?,
    ))
}

#[derive(Clone, Debug, serde::Serialize, utoipa::ToSchema)]
pub(crate) struct AudioCacheAdminView {
    revision: Revision,
    max_bytes: u64,
    tracks_ahead: u8,
    defaults: collector_app::AudioCachePolicy,
    used_bytes: u64,
    file_count: u64,
    active_conversions: u64,
    path: String,
}

fn audio_cache_path_display(state: &AppState) -> String {
    if !state.file_settings.audio_cache.path.is_empty() {
        state.file_settings.audio_cache.path.clone()
    } else {
        state.audio_cache.store().root().display().to_string()
    }
}

fn build_audio_cache_admin_view(
    state: &AppState,
    settings: collector_app::AudioCacheSettings,
    stats: collector_app::AudioCacheStats,
) -> AudioCacheAdminView {
    AudioCacheAdminView {
        revision: settings.revision,
        max_bytes: settings.max_bytes,
        tracks_ahead: settings.tracks_ahead,
        defaults: state.audio_cache_defaults,
        used_bytes: stats.used_bytes,
        file_count: stats.file_count,
        active_conversions: stats.active_conversions,
        path: audio_cache_path_display(state),
    }
}

#[utoipa::path(get, path="/api/v1/admin/audio-cache", responses((status=200,body=AudioCacheAdminView),(status=403)))]
pub(crate) async fn audio_cache_admin(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
) -> ApiResult<Json<AudioCacheAdminView>> {
    Ok(Json(
        blocking(move || {
            let settings = state
                .service
                .audio_cache_settings(&actor, state.audio_cache_defaults)?;
            let stats = state.audio_cache.stats()?;
            Ok(build_audio_cache_admin_view(&state, settings, stats))
        })
        .await?,
    ))
}

#[utoipa::path(put, path="/api/v1/admin/audio-cache", params(("Idempotency-Key" = String, Header)), request_body=collector_app::UpdateAudioCacheSettings, responses((status=200,body=AudioCacheAdminView),(status=400),(status=403),(status=409)))]
pub(crate) async fn update_audio_cache_admin(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Json(command): Json<collector_app::UpdateAudioCacheSettings>,
) -> ApiResult<Json<AudioCacheAdminView>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            let _guard = state.audio_cache_admin_lock.lock().map_err(|_| {
                Error::Unavailable("conversion cache settings lock poisoned".into())
            })?;
            let _saved = state.service.update_audio_cache_settings(
                &actor,
                state.audio_cache_defaults,
                command,
                &context,
            )?;
            let latest = state
                .service
                .audio_cache_policy(state.audio_cache_defaults)?;
            state
                .audio_prefetch
                .set_enabled(latest.policy().effective_tracks_ahead() > 0);
            let stats = state.audio_cache.set_max_bytes(latest.max_bytes)?;
            Ok(build_audio_cache_admin_view(&state, latest, stats))
        })
        .await?,
    ))
}

#[utoipa::path(post, path="/api/v1/admin/audio-cache/clear", params(("Idempotency-Key" = String, Header)), responses((status=200,body=AudioCacheAdminView),(status=403)))]
pub(crate) async fn clear_audio_cache_admin(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
) -> ApiResult<Json<AudioCacheAdminView>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            let _guard = state.audio_cache_admin_lock.lock().map_err(|_| {
                Error::Unavailable("conversion cache settings lock poisoned".into())
            })?;
            let stats = state.service.clear_audio_cache(&actor, &context, || {
                state.audio_prefetch.cancel_pending();
                state.audio_cache.clear()
            })?;
            let settings = state
                .service
                .audio_cache_settings(&actor, state.audio_cache_defaults)?;
            Ok(build_audio_cache_admin_view(&state, settings, stats))
        })
        .await?,
    ))
}
#[utoipa::path(get,path="/api/v1/collections/{id}/cd-settings",params(("id"=CollectionId,Path)),responses((status=200,body=collector_app::CdLibrarySettings),(status=403)))]
pub(crate) async fn cd_library_settings(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<CollectionId>,
) -> ApiResult<Json<collector_app::CdLibrarySettings>> {
    Ok(Json(
        blocking(move || state.service.cd_library_settings(&actor, id)).await?,
    ))
}
#[utoipa::path(put,path="/api/v1/collections/{id}/cd-settings",params(("id"=CollectionId,Path)),request_body=collector_app::UpdateCdLibrarySettings,responses((status=200,body=collector_app::CdLibrarySettings),(status=403),(status=409)))]
pub(crate) async fn update_cd_library_settings(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<CollectionId>,
    Json(command): Json<collector_app::UpdateCdLibrarySettings>,
) -> ApiResult<Json<collector_app::CdLibrarySettings>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .update_cd_library_settings(&actor, id, command, &context)
        })
        .await?,
    ))
}
#[utoipa::path(post,path="/api/v1/items/{id}/accuraterip-check",params(("id"=ItemId,Path)),request_body=collector_app::CheckAccurateRip,responses((status=202,body=JobAccepted),(status=403)))]
pub(crate) async fn check_accuraterip(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Path(id): Path<ItemId>,
    Json(command): Json<collector_app::CheckAccurateRip>,
) -> ApiResult<(StatusCode, Json<JobAccepted>)> {
    let context = command_context(&headers)?;
    let job_id = blocking(move || {
        state
            .service
            .check_accuraterip(&actor, id, command, &context)
    })
    .await?;
    Ok((StatusCode::ACCEPTED, Json(JobAccepted { job_id })))
}

#[utoipa::path(get,path="/api/v1/items/{id}/accuraterip-checks",params(("id"=ItemId,Path)),responses((status=200,body=Vec<collector_app::AccurateRipCheckView>),(status=403)))]
pub(crate) async fn accuraterip_checks(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Path(id): Path<ItemId>,
) -> ApiResult<Json<Vec<collector_app::AccurateRipCheckView>>> {
    Ok(Json(
        blocking(move || state.service.accuraterip_checks(&actor, id)).await?,
    ))
}
