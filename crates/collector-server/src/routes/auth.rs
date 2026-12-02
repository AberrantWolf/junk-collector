use crate::routes::*;
use crate::*;
use collector_api_types::NativeCredentialIssue;

#[derive(serde::Serialize, utoipa::ToSchema)]
pub struct IdentityResponse {
    pub server_id: ServerId,
    pub protocol_version: u16,
}

#[derive(serde::Serialize, utoipa::ToSchema)]
pub struct FeaturesResponse {
    pub default_username: Option<String>,
    pub multi_user: bool,
    pub curation: bool,
    pub administration: bool,
    pub passkeys: bool,
    pub passkeys_unavailable_reason: Option<passkeys::UnavailableReason>,
}

#[utoipa::path(get, path = "/api/v1/identity", responses((status = 200, body = IdentityResponse)))]
pub(crate) async fn identity(State(state): State<AppState>) -> Json<IdentityResponse> {
    Json(IdentityResponse {
        server_id: state.pairing.server_id,
        protocol_version: 1,
    })
}
#[utoipa::path(get, path = "/api/v1/features", responses((status = 200, body = FeaturesResponse)))]
pub(crate) async fn features(State(state): State<AppState>) -> ApiResult<Json<FeaturesResponse>> {
    let default_username = if state.multi_user {
        None
    } else {
        let service = state.service.clone();
        Some(blocking(move || service.default_login_username()).await?)
    };
    Ok(Json(FeaturesResponse {
        default_username,
        multi_user: state.multi_user,
        curation: state.exposure.allows(state.ingress, Surface::Curation),
        administration: administration_reachable(&state),
        passkeys: state.passkeys.get().is_some(),
        passkeys_unavailable_reason: state.passkeys.unavailable_reason(),
    }))
}
#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct Login {
    username: String,
    password: String,
    #[serde(default)]
    device_name: String,
}
#[utoipa::path(post, path = "/api/v1/auth/login", request_body = Login, responses((status = 200, body = serde_json::Value), (status = 401)))]
pub(crate) async fn login(
    State(state): State<AppState>,
    peer: Option<axum::Extension<DirectPeer>>,
    headers: HeaderMap,
    Json(input): Json<Login>,
) -> ApiResult<Response> {
    let peer = peer
        .as_ref()
        .map(|peer| peer.0.0.as_str())
        .unwrap_or("unknown-direct-peer");
    state
        .rate_limits
        .check_authentication(&input.username, peer)?;
    let (token, actor) = blocking(move || {
        state
            .service
            .login(&input.username, &input.password, &input.device_name)
    })
    .await?;
    session_response(token, actor, &headers)
}
pub(crate) fn session_response(
    token: String,
    actor: AuthenticatedPrincipal,
    _headers: &HeaderMap,
) -> ApiResult<Response> {
    let actor = actor.principal;
    let mut response = Json(serde_json::json!({"principal":actor})).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&format!(
            "collector_session={token}; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=2592000"
        ))
        .map_err(|_| Error::Invalid("invalid session".into()))?,
    );
    Ok(response)
}
#[utoipa::path(post, path = "/api/v1/auth/logout", responses((status = 204), (status = 401)))]
pub(crate) async fn logout(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
) -> ApiResult<Response> {
    if let Some(device) = actor.device_id {
        blocking(move || state.service.logout_session(&actor, device)).await?;
    }
    Ok((
        [(
            header::SET_COOKIE,
            "collector_session=; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=0",
        )],
        StatusCode::NO_CONTENT,
    )
        .into_response())
}
#[utoipa::path(get, path = "/api/v1/me", responses((status = 200, body = Principal), (status = 401)))]
pub(crate) async fn me(RequestPrincipal(actor): RequestPrincipal) -> ApiResult<Json<Principal>> {
    Ok(Json(actor))
}
#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct ProfileChange {
    expected_revision: Revision,
    display_name: String,
}

#[utoipa::path(put, path = "/api/v1/me/profile", params(("Idempotency-Key" = String, Header)), request_body = ProfileChange, responses((status = 200, body = AccountView), (status = 401), (status = 403), (status = 409)))]
pub(crate) async fn update_profile(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
    headers: HeaderMap,
    Json(input): Json<ProfileChange>,
) -> ApiResult<Json<AccountView>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state.service.update_profile(
                &actor,
                input.expected_revision,
                &input.display_name,
                &context,
            )
        })
        .await?,
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChangePassword {
    expected_revision: Revision,
    new_password: String,
    confirmation: String,
}
#[utoipa::path(put, path = "/api/v1/security/password", request_body = ChangePassword, responses((status = 200, body = Revision), (status = 401), (status = 403), (status = 409)))]
pub(crate) async fn change_password(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
    headers: HeaderMap,
    Json(input): Json<ChangePassword>,
) -> ApiResult<Json<Revision>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state.service.change_password(
                &actor,
                input.expected_revision,
                &input.new_password,
                &input.confirmation,
                &context,
            )
        })
        .await?,
    ))
}
#[utoipa::path(post, path = "/api/v1/security/revoke-other-access", responses((status = 204), (status = 401), (status = 403)))]
pub(crate) async fn revoke_other_access(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
    headers: HeaderMap,
) -> ApiResult<StatusCode> {
    let context = command_context(&headers)?;
    blocking(move || state.service.revoke_other_access(&actor, &context)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(get, path = "/api/v1/me/profile", responses((status = 200, body = AccountView), (status = 401)))]
pub(crate) async fn profile(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
) -> ApiResult<Json<AccountView>> {
    Ok(Json(blocking(move || state.service.profile(&actor)).await?))
}
#[utoipa::path(get, path = "/api/v1/me/metadata-preferences", responses((status = 200, body = MetadataPreferences), (status = 401)))]
pub(crate) async fn metadata_preferences(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
) -> ApiResult<Json<MetadataPreferences>> {
    Ok(Json(
        blocking(move || state.service.metadata_preferences(&actor)).await?,
    ))
}
#[utoipa::path(put, path = "/api/v1/me/metadata-preferences", params(("Idempotency-Key" = String, Header)), request_body = UpdateMetadataPreferences, responses((status = 200, body = MetadataPreferences), (status = 401), (status = 409)))]
pub(crate) async fn update_metadata_preferences(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    headers: HeaderMap,
    Json(command): Json<UpdateMetadataPreferences>,
) -> ApiResult<Json<MetadataPreferences>> {
    let context = command_context(&headers)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .update_metadata_preferences(&actor, command, &context)
        })
        .await?,
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct RecoverAccount {
    username: String,
    code: String,
    new_password: String,
    #[serde(default)]
    device_name: String,
}

#[utoipa::path(post, path = "/api/v1/auth/recovery", request_body = RecoverAccount, responses((status = 200, body = serde_json::Value), (status = 401), (status = 429)))]
pub(crate) async fn recover(
    State(state): State<AppState>,
    peer: Option<axum::Extension<DirectPeer>>,
    headers: HeaderMap,
    Json(input): Json<RecoverAccount>,
) -> ApiResult<Response> {
    let peer = peer
        .as_ref()
        .map(|peer| peer.0.0.as_str())
        .unwrap_or("unknown-direct-peer");
    state
        .rate_limits
        .check_authentication(&input.username, peer)?;
    let (token, actor) = blocking(move || {
        state.service.recover_account(
            &input.username,
            &input.code,
            &input.new_password,
            &input.device_name,
        )
    })
    .await?;
    session_response(token, actor, &headers)
}
#[utoipa::path(get, path = "/api/v1/pairing", responses((status = 200, body = Pairing), (status = 401)))]
pub(crate) async fn pairing(
    State(state): State<AppState>,
    _: RequestPrincipal,
) -> ApiResult<Json<Pairing>> {
    Ok(Json(state.pairing))
}
#[utoipa::path(delete, path = "/api/v1/devices/{id}", params(("id" = DeviceId, Path), ("Idempotency-Key" = String, Header)), responses((status = 204), (status = 401), (status = 409)))]
pub(crate) async fn revoke(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
    headers: HeaderMap,
    Path(id): Path<DeviceId>,
) -> ApiResult<StatusCode> {
    let context = command_context(&headers)?;
    blocking(move || state.service.revoke_session(&actor, id, &context)).await?;
    Ok(StatusCode::NO_CONTENT)
}
#[derive(Deserialize, utoipa::IntoParams)]
pub(crate) struct SecurityPageQuery {
    cursor: Option<String>,
    limit: Option<u16>,
}

#[utoipa::path(get, path = "/api/v1/security/sessions", params(SecurityPageQuery), responses((status = 200, body = Page<SessionView>), (status = 401)))]
pub(crate) async fn sessions(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
    Query(query): Query<SecurityPageQuery>,
) -> ApiResult<Json<Page<SessionView>>> {
    Ok(Json(
        blocking(move || {
            state
                .service
                .sessions_page(&actor, query.cursor.as_deref(), query.limit.unwrap_or(50))
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/security/recovery-codes", responses((status = 200, body = Vec<String>), (status = 401), (status = 403)))]
pub(crate) async fn replace_recovery_codes(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
) -> ApiResult<Json<Vec<String>>> {
    Ok(Json(
        blocking(move || state.service.replace_recovery_codes(&actor)).await?,
    ))
}

#[utoipa::path(get, path = "/api/v1/security/recovery-codes", responses((status = 200, body = RecoveryCodesStatus), (status = 401)))]
pub(crate) async fn recovery_codes_status(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
) -> ApiResult<Json<RecoveryCodesStatus>> {
    Ok(Json(
        blocking(move || state.service.recovery_codes_status(&actor)).await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/security/recovery-prompt/dismiss", responses((status = 204), (status = 401)))]
pub(crate) async fn dismiss_recovery_prompt(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
) -> ApiResult<StatusCode> {
    blocking(move || state.service.dismiss_recovery_prompt(&actor)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(get, path = "/api/v1/security/passkeys", params(SecurityPageQuery), responses((status = 200, body = Page<PasskeyView>), (status = 401)))]
pub(crate) async fn list_passkeys(
    State(state): State<AppState>,
    RequestPrincipal(actor): RequestPrincipal,
    Query(query): Query<SecurityPageQuery>,
) -> ApiResult<Json<Page<PasskeyView>>> {
    Ok(Json(
        blocking(move || {
            state
                .service
                .passkeys_page(&actor, query.cursor.as_deref(), query.limit.unwrap_or(50))
        })
        .await?,
    ))
}

#[derive(Deserialize, utoipa::IntoParams)]
pub(crate) struct ExpectedRevision {
    pub(crate) expected_revision: Revision,
}

#[utoipa::path(delete, path = "/api/v1/security/passkeys/{id}", params(("id" = PasskeyId, Path), ExpectedRevision, ("Idempotency-Key" = String, Header)), responses((status = 204), (status = 401), (status = 403), (status = 409)))]
pub(crate) async fn revoke_passkey(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
    headers: HeaderMap,
    Path(id): Path<PasskeyId>,
    Query(query): Query<ExpectedRevision>,
) -> ApiResult<StatusCode> {
    let context = command_context(&headers)?;
    state
        .service
        .revoke_passkey(&actor, id, query.expected_revision, &context)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(post, path = "/api/v1/enrollments/start", request_body = StartEnrollment, responses((status = 200, body = EnrollmentStart), (status = 401), (status = 429)))]
pub(crate) async fn start_enrollment(
    State(state): State<AppState>,
    peer: Option<axum::Extension<DirectPeer>>,
    Json(input): Json<StartEnrollment>,
) -> ApiResult<Json<EnrollmentStart>> {
    let peer = peer
        .as_ref()
        .map(|peer| peer.0.0.as_str())
        .unwrap_or("unknown-direct-peer");
    state.rate_limits.check_enrollment("unbound", peer)?;
    Ok(Json(
        blocking(move || state.service.start_enrollment(&input.device_name, "/pair")).await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/enrollments/preview", request_body = ApproveEnrollment, responses((status = 200, body = EnrollmentView), (status = 401), (status = 400)))]
pub(crate) async fn preview_enrollment(
    State(state): State<AppState>,
    peer: Option<axum::Extension<DirectPeer>>,
    RequestAuth(actor): RequestAuth,
    Json(input): Json<ApproveEnrollment>,
) -> ApiResult<Json<EnrollmentView>> {
    let peer = peer
        .as_ref()
        .map(|p| p.0.0.as_str())
        .unwrap_or("unknown-direct-peer");
    state
        .rate_limits
        .check_enrollment(&actor.principal.user_id.to_string(), peer)?;
    Ok(Json(
        blocking(move || state.service.preview_enrollment(&actor, &input.user_code)).await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/enrollments/approve", request_body = ApproveEnrollment, responses((status = 200, body = EnrollmentView), (status = 401), (status = 403), (status = 410)))]
pub(crate) async fn approve_enrollment(
    State(state): State<AppState>,
    peer: Option<axum::Extension<DirectPeer>>,
    RequestAuth(actor): RequestAuth,
    Json(input): Json<ApproveEnrollment>,
) -> ApiResult<Json<EnrollmentView>> {
    let peer = peer
        .as_ref()
        .map(|p| p.0.0.as_str())
        .unwrap_or("unknown-direct-peer");
    state
        .rate_limits
        .check_enrollment(&actor.principal.user_id.to_string(), peer)?;
    Ok(Json(
        blocking(move || state.service.approve_enrollment(&actor, &input.user_code)).await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/enrollments/{id}/complete", params(("id" = EnrollmentId, Path)), request_body = CompleteEnrollment, responses((status = 200, body = EnrollmentCompletion<Pairing>), (status = 401), (status = 410), (status = 429)))]
pub(crate) async fn complete_enrollment(
    State(state): State<AppState>,
    peer: Option<axum::Extension<DirectPeer>>,
    Path(id): Path<EnrollmentId>,
    Json(input): Json<CompleteEnrollment>,
) -> ApiResult<Json<EnrollmentCompletion<Pairing>>> {
    let peer = peer
        .as_ref()
        .map(|peer| peer.0.0.as_str())
        .unwrap_or("unknown-direct-peer");
    state.rate_limits.check_enrollment(&id.to_string(), peer)?;
    let issue = blocking({
        let state = state.clone();
        move || {
            state
                .service
                .complete_enrollment(id, &input.completion_secret)
        }
    })
    .await?;
    Ok(Json(EnrollmentCompletion {
        issue,
        pairing: state.pairing,
    }))
}

#[utoipa::path(post, path = "/api/v1/enrollments/{id}/status", params(("id" = EnrollmentId, Path)), request_body = CompleteEnrollment, responses((status = 200, body = EnrollmentView), (status = 401), (status = 429)))]
pub(crate) async fn enrollment_status(
    State(state): State<AppState>,
    peer: Option<axum::Extension<DirectPeer>>,
    Path(id): Path<EnrollmentId>,
    Json(input): Json<CompleteEnrollment>,
) -> ApiResult<Json<EnrollmentView>> {
    let peer = peer
        .as_ref()
        .map(|peer| peer.0.0.as_str())
        .unwrap_or("unknown-direct-peer");
    state.rate_limits.check_enrollment_poll(peer)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .enrollment_status(id, &input.completion_secret, false)
        })
        .await?,
    ))
}
#[utoipa::path(post, path = "/api/v1/enrollments/{id}/cancel", params(("id" = EnrollmentId, Path)), request_body = CompleteEnrollment, responses((status = 200, body = EnrollmentView), (status = 401), (status = 429)))]
pub(crate) async fn cancel_native_enrollment(
    State(state): State<AppState>,
    peer: Option<axum::Extension<DirectPeer>>,
    Path(id): Path<EnrollmentId>,
    Json(input): Json<CompleteEnrollment>,
) -> ApiResult<Json<EnrollmentView>> {
    let peer = peer
        .as_ref()
        .map(|peer| peer.0.0.as_str())
        .unwrap_or("unknown-direct-peer");
    state.rate_limits.check_enrollment_poll(peer)?;
    Ok(Json(
        blocking(move || {
            state
                .service
                .enrollment_status(id, &input.completion_secret, true)
        })
        .await?,
    ))
}

#[utoipa::path(delete, path = "/api/v1/enrollments/{id}", params(("id" = EnrollmentId, Path)), responses((status = 204), (status = 401), (status = 410)))]
pub(crate) async fn cancel_enrollment(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
    Path(id): Path<EnrollmentId>,
) -> ApiResult<StatusCode> {
    blocking(move || state.service.cancel_enrollment(&actor, id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(get, path = "/api/v1/security/native-devices", params(SecurityPageQuery), responses((status = 200, body = Page<NativeDeviceView>), (status = 401)))]
pub(crate) async fn native_devices(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
    Query(query): Query<SecurityPageQuery>,
) -> ApiResult<Json<Page<NativeDeviceView>>> {
    Ok(Json(
        blocking(move || {
            state.service.native_devices_page(
                &actor,
                query.cursor.as_deref(),
                query.limit.unwrap_or(50),
            )
        })
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/security/native-devices/current/renew", responses((status = 200, body = NativeCredentialIssue), (status = 401), (status = 403), (status = 429)))]
pub(crate) async fn renew_native_device(
    State(state): State<AppState>,
    peer: Option<axum::Extension<DirectPeer>>,
    RequestAuth(actor): RequestAuth,
) -> ApiResult<Json<NativeCredentialIssue>> {
    let peer = peer
        .as_ref()
        .map(|peer| peer.0.0.as_str())
        .unwrap_or("unknown-direct-peer");
    state
        .rate_limits
        .check_enrollment(&actor.principal.user_id.to_string(), peer)?;
    Ok(Json(
        blocking(move || state.service.renew_native_credential(&actor)).await?,
    ))
}

#[utoipa::path(delete, path = "/api/v1/security/native-devices/{id}", params(("id" = NativeCredentialId, Path), ExpectedRevision, ("Idempotency-Key" = String, Header)), responses((status = 204), (status = 401), (status = 403), (status = 409)))]
pub(crate) async fn revoke_native_device(
    State(state): State<AppState>,
    RequestAuth(actor): RequestAuth,
    headers: HeaderMap,
    Path(id): Path<NativeCredentialId>,
    Query(query): Query<ExpectedRevision>,
) -> ApiResult<StatusCode> {
    let context = command_context(&headers)?;
    blocking(move || {
        state
            .service
            .revoke_native_device(&actor, id, query.expected_revision, &context)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
