use crate::*;

#[derive(Clone)]
pub(crate) struct DirectPeer(pub(crate) String);
pub struct ApiError(pub Error);
impl From<Error> for ApiError {
    fn from(e: Error) -> Self {
        Self(e)
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        if let Error::RateLimited(seconds) = self.0 {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, seconds.to_string())],
                Json(serde_json::json!({"error":{"code":"rate_limited","message":"Too many requests; try again later."}})),
            )
                .into_response();
        }
        let (status, code, message) = match &self.0 {
            Error::Invalid(m) => (StatusCode::BAD_REQUEST, "invalid_request", m.clone()),
            Error::NotFound => (StatusCode::NOT_FOUND, "not_found", "Not found".into()),
            Error::UnknownAccount => (
                StatusCode::NOT_FOUND,
                "unknown_account",
                "No account has that username".into(),
            ),
            Error::Unauthenticated => (
                StatusCode::UNAUTHORIZED,
                "unauthenticated",
                "Sign in to continue".into(),
            ),
            Error::Forbidden => (StatusCode::FORBIDDEN, "forbidden", "Access denied".into()),
            Error::RecentAuthenticationRequired => (
                StatusCode::FORBIDDEN,
                "recent_authentication_required",
                "For your safety, sign in again to do this".into(),
            ),
            Error::LastAdministrator => (
                StatusCode::CONFLICT,
                "last_administrator",
                "At least one enabled administrator must remain".into(),
            ),
            Error::LastOwner => (
                StatusCode::CONFLICT,
                "last_owner",
                "Every collection needs an enabled owner".into(),
            ),
            Error::DefaultReassignmentRequired => (
                StatusCode::CONFLICT,
                "default_reassignment_required",
                "Choose another default account before disabling this one".into(),
            ),
            Error::EnrollmentExpired => (
                StatusCode::GONE,
                "expired_enrollment",
                "That enrollment has expired; start a new one".into(),
            ),
            Error::EnrollmentCancelled => (
                StatusCode::GONE,
                "cancelled_enrollment",
                "That enrollment was cancelled".into(),
            ),
            Error::CredentialRevoked => (
                StatusCode::UNAUTHORIZED,
                "revoked_credential",
                "Credential revoked or expired".into(),
            ),
            Error::Conflict => (
                StatusCode::CONFLICT,
                "revision_conflict",
                "This changed since you loaded it; refresh and try again".into(),
            ),
            Error::IdempotencyConflict => (
                StatusCode::CONFLICT,
                "idempotency_conflict",
                "That Idempotency-Key was already used for a different command".into(),
            ),
            Error::CommandInProgress => (
                StatusCode::CONFLICT,
                "command_in_progress",
                "Already in progress".into(),
            ),
            Error::JobCancelled => (
                StatusCode::CONFLICT,
                "job_cancelled",
                "That job was cancelled".into(),
            ),
            Error::CancellationTooLate => (
                StatusCode::CONFLICT,
                "cancellation_too_late",
                "Too late to cancel".into(),
            ),
            Error::RateLimited(_) => unreachable!("handled above"),
            Error::CatalogBusy => (
                StatusCode::SERVICE_UNAVAILABLE,
                "catalog_busy",
                self.0.to_string(),
            ),
            Error::ArchiveCheckOverdue => (
                StatusCode::SERVICE_UNAVAILABLE,
                "unavailable",
                self.0.to_string(),
            ),
            Error::Unavailable(m) => (StatusCode::SERVICE_UNAVAILABLE, "unavailable", m.clone()),
            Error::Busy(m) => (StatusCode::CONFLICT, "busy", m.clone()),
            Error::Storage(_) => {
                tracing::error!(error=%self.0,"storage operation failed");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "storage_error",
                    "Storage error; see the server log".into(),
                )
            }
            Error::PreparedMediaInvalid => (
                StatusCode::CONFLICT,
                "prepared_media_invalid",
                "An extra format file is damaged; the original files are intact. Make the extra format again."
                    .into(),
            ),
        };
        (
            status,
            Json(serde_json::json!({"error":{"code":code,"message":message}})),
        )
            .into_response()
    }
}
pub(crate) type ApiResult<T> = std::result::Result<T, ApiError>;
pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> collector_core::Result<T> + Send + 'static,
) -> ApiResult<T> {
    let enqueued = Instant::now();
    tokio::task::spawn_blocking(move || {
        let wait = enqueued.elapsed();
        if wait >= std::time::Duration::from_millis(50) {
            tracing::debug!(wait_ms = wait.as_millis(), "blocking request queue wait");
        }
        f()
    })
    .await
    .map_err(|error| {
        tracing::error!(%error, "blocking request worker failed");
        ApiError(Error::Unavailable(
            if error.is_panic() {
                "Internal error; see the server log"
            } else {
                "Request cancelled"
            }
            .into(),
        ))
    })?
    .map_err(Into::into)
}
pub(crate) fn browser_session_cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::COOKIE)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| {
            s.split(';')
                .map(str::trim)
                .find_map(|p| p.strip_prefix("collector_session="))
        })
}
pub(crate) async fn authenticated(
    state: &AppState,
    headers: &HeaderMap,
) -> ApiResult<AuthenticatedPrincipal> {
    let service = state.service.clone();
    let headers = headers.clone();
    blocking(move || authenticate_request(&service, &headers)).await
}

pub(crate) fn authenticate_request(
    service: &CollectionService,
    headers: &HeaderMap,
) -> collector_core::Result<AuthenticatedPrincipal> {
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "));
    let cookie = browser_session_cookie(headers);
    let authenticated = if let Some(cookie) = cookie {
        service.authenticate(cookie)?
    } else {
        let bearer = bearer.ok_or(Error::Unauthenticated)?;
        bearer_authentication(service.authenticate_native(bearer), || {
            service.authenticate(bearer)
        })?
    };
    // This is a precondition, never an alternative source of authentication.
    // It binds a browser command to its submitting account across cookie changes.
    if let Some(expected) = headers.get("x-collector-actor") {
        let expected = expected
            .to_str()
            .ok()
            .and_then(|value| value.parse::<UserId>().ok());
        if expected != Some(authenticated.principal.user_id) {
            return Err(Error::Unauthenticated);
        }
    }
    Ok(authenticated)
}

pub(crate) struct RequestAuth(pub(crate) AuthenticatedPrincipal);
pub(crate) struct RequestPrincipal(pub(crate) Principal);

impl axum::extract::FromRequestParts<AppState> for RequestAuth {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> std::result::Result<Self, Self::Rejection> {
        if let Some(auth) = parts.extensions.get::<AuthenticatedPrincipal>().cloned() {
            return Ok(Self(auth));
        }
        let auth = authenticated(state, &parts.headers).await?;
        parts.extensions.insert(auth.clone());
        Ok(Self(auth))
    }
}

impl axum::extract::FromRequestParts<AppState> for RequestPrincipal {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> std::result::Result<Self, Self::Rejection> {
        Ok(Self(
            RequestAuth::from_request_parts(parts, state)
                .await?
                .0
                .principal,
        ))
    }
}

// Reject untrusted large uploads before body extractors allocate or parse them.
// Collection-specific authority is still checked by each application command.
pub(crate) async fn authenticated_api(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> ApiResult<Response> {
    if request
        .extensions()
        .get::<AuthenticatedPrincipal>()
        .is_none()
    {
        let auth = authenticated(&state, request.headers()).await?;
        request.extensions_mut().insert(auth);
    }
    Ok(next.run(request).await)
}

pub(crate) async fn administrator_api(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> ApiResult<Response> {
    let auth = match request
        .extensions()
        .get::<AuthenticatedPrincipal>()
        .cloned()
    {
        Some(auth) => auth,
        None => {
            let auth = authenticated(&state, request.headers()).await?;
            request.extensions_mut().insert(auth.clone());
            auth
        }
    };
    state.service.require_administrator(&auth.principal)?;
    Ok(next.run(request).await)
}
pub(crate) fn command_context(headers: &HeaderMap) -> ApiResult<CommandContext> {
    let key = headers
        .get("idempotency-key")
        .ok_or_else(|| Error::Invalid("Idempotency-Key is required".into()))?
        .to_str()
        .map_err(|_| Error::Invalid("Idempotency-Key must be valid ASCII".into()))?;
    Ok(CommandContext::new(key)?)
}
