use crate::*;

pub(crate) async fn security(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let modifying = !matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS
    );
    let path = request.uri().path();
    let enrollment_bootstrap = path == "/api/v1/enrollments/start"
        || (path.starts_with("/api/v1/enrollments/")
            && (path.ends_with("/complete")
                || path.ends_with("/status")
                || path.ends_with("/cancel")));
    let origin = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok());
    let accepted_origin = origin.is_some_and(|candidate| {
        normalized_origin_header(candidate).is_some_and(|candidate| {
            state.allowed_origins.iter().any(|allowed| {
                normalized_configured_origin(allowed).as_deref() == Some(candidate.as_str())
            })
        })
    });
    // Static ESM requests also carry Origin. They must load on an unconfigured
    // address so the UI can explain the rejected login. Router composition still
    // controls which management assets exist; APIs retain exact-Origin checks.
    if origin.is_some() && !accepted_origin && (modifying || path.starts_with("/api/")) {
        return (StatusCode::FORBIDDEN, Json(serde_json::json!({"error": {"code": "origin_not_allowed", "message": "This address is not in allowed_origins. Run doctor on the server."}}))).into_response();
    }
    let mut request = request;
    if modifying && !accepted_origin && !enrollment_bootstrap {
        let has_cookie = browser_session_cookie(request.headers()).is_some();
        let bearer = request
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .map(str::to_owned);
        let native_auth = match bearer {
            Some(credential) if !has_cookie => {
                let service = state.service.clone();
                match blocking(move || service.authenticate_native(&credential)).await {
                    Ok(auth) => auth,
                    Err(error) => return error.into_response(),
                }
            }
            _ => {
                return (StatusCode::FORBIDDEN, Json(serde_json::json!({"error": {"code": "origin_not_allowed", "message": "This address is not in allowed_origins. Run doctor on the server."}}))).into_response();
            }
        };
        if request.headers().get("x-collector-actor").is_none() {
            request.extensions_mut().insert(native_auth);
        }
    }
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|peer| peer.0.ip().to_string())
        .unwrap_or_else(|| "unknown-direct-peer".into());
    request.extensions_mut().insert(DirectPeer(peer));
    let mut response = next.run(request).await;
    for (key, value) in [
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("x-frame-options", "DENY"),
        ("cache-control", "private, no-store"),
    ] {
        response
            .headers_mut()
            .insert(key, HeaderValue::from_static(value));
    }
    response
        .headers_mut()
        .entry(header::CONTENT_SECURITY_POLICY)
        .or_insert(HeaderValue::from_static(concat!(
            "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' blob:; ",
            "media-src 'self' blob:; connect-src 'self'; frame-ancestors 'none'; ",
            "base-uri 'none'; form-action 'self'"
        )));
    response
}

pub(crate) fn normalized_configured_origin(value: &str) -> Option<String> {
    let parsed = url::Url::parse(value).ok()?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.path() != "/"
    {
        return None;
    }
    Some(parsed.origin().ascii_serialization())
}

pub(crate) fn normalized_origin_header(value: &str) -> Option<String> {
    let normalized = normalized_configured_origin(value)?;
    (value == normalized).then_some(normalized)
}
pub(crate) async fn index(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let signed_in = match browser_session_cookie(&headers).map(str::to_owned) {
        Some(token) => {
            let service = state.service.clone();
            blocking(move || Ok(service.authenticate(&token).is_ok()))
                .await
                .unwrap_or(false)
        }
        None => false,
    };
    let html = include_str!("../../../web/dist/index.html");
    let html = if signed_in {
        std::borrow::Cow::Owned(html.replacen(
            "<head>",
            concat!(
                "<head><meta name=\"collector-session\" content=\"active\">",
                "<meta name=\"collector-version\" content=\"",
                env!("CARGO_PKG_VERSION"),
                "\">"
            ),
            1,
        ))
    } else {
        std::borrow::Cow::Borrowed(html)
    };
    let mut response = ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], html).into_response();
    // Only signed-in browser documents need the alternate playback origins.
    if signed_in {
        let mut connect_origins = state
            .local_playback
            .as_ref()
            .map(|local| local.connect_origins())
            .unwrap_or_default();
        let media_origin = state
            .remote_media
            .as_ref()
            .and_then(|remote| url::Url::parse(&remote.base_url).ok())
            .map(|url| url.origin().ascii_serialization())
            .unwrap_or_default();
        if !media_origin.is_empty() {
            connect_origins.push(media_origin.clone());
        }
        if !connect_origins.is_empty() {
            let csp = format!(
                "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' blob:; \
                 media-src 'self' blob: {media_origin}; connect-src 'self' {}; \
                 frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
                connect_origins.join(" ")
            );
            if let Ok(value) = HeaderValue::from_str(&csp) {
                response
                    .headers_mut()
                    .insert(header::CONTENT_SECURITY_POLICY, value);
            }
        }
    }
    response
}
pub(crate) async fn app_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../../../web/dist/app.js"),
    )
}
pub(crate) async fn app_css() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("../../../web/dist/app.css"),
    )
}
pub(crate) async fn security_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../../../web/dist/security.js"),
    )
}
pub(crate) async fn library_preparation_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript")],
        include_str!("../../../web/dist/library-preparation.js"),
    )
}
pub(crate) async fn library_activity_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript")],
        include_str!("../../../web/dist/library-activity.js"),
    )
}
pub(crate) async fn library_imports_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript")],
        include_str!("../../../web/dist/library-imports.js"),
    )
}

pub(crate) async fn library_metadata_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../../../web/dist/library-metadata.js"),
    )
}
pub(crate) async fn curation_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../../../web/dist/curation.js"),
    )
}
pub(crate) async fn collection_access_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../../../web/dist/collection-access.js"),
    )
}
pub(crate) async fn administration_js() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../../../web/dist/administration.js"),
    )
}
