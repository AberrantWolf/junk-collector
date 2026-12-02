//! UI-independent connection trust, endpoint policy and offline cache planning.
mod library;
mod local_playback;
mod media;
pub use collector_api_types;
pub use collector_core;
use collector_core::*;
pub use media::{MediaCancellation, RangeReader};
use serde::{Deserialize, Serialize};
use url::Url;
pub use url::Url as ServerUrl;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ConnectionKey {
    pub server_id: ServerId,
    pub user_id: UserId,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct EnrolledCredential {
    #[serde(default)]
    pub user_id: Option<UserId>,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub display_name: String,
    pub server_id: ServerId,
    pub credential_id: NativeCredentialId,
    pub credential: String,
    pub expires_at: chrono::DateTime<chrono::Utc>,
    pub pairing: Pairing,
    #[serde(default)]
    pub trust: ConnectionTrust,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionTrust {
    #[default]
    PinnedCertificate,
    SystemHttps,
}

/// Normal HTTPS trust, including locally installed system roots. Never follows redirects.
pub fn system_https_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(std::time::Duration::from_secs(5))
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(client_error)
}

/// Platform clients implement this port with Keychain, Credential Manager, or
/// an equivalent OS-protected secret store. Core client code never chooses a
/// filesystem location for bearer credentials.
pub trait NativeCredentialStorage: Send + Sync {
    fn save(&self, credential: &EnrolledCredential) -> Result<()>;
    fn load(&self, key: ConnectionKey) -> Result<Option<EnrolledCredential>>;
    fn remove(&self, key: ConnectionKey) -> Result<()>;
    fn load_legacy(&self, server: ServerId) -> Result<Option<EnrolledCredential>>;
    fn remove_legacy(&self, server: ServerId) -> Result<()>;
}

pub use collector_api_types::{EnrollmentPhase, EnrollmentStart, EnrollmentView};

#[derive(Clone, Serialize, Deserialize)]
pub struct PendingEnrollment {
    base_url: Url,
    expected_server: ServerId,
    pub start: EnrollmentStart,
    trust: ConnectionTrust,
    #[serde(default)]
    pinned_pairing: Option<Pairing>,
}

#[derive(Deserialize)]
struct Identity {
    server_id: ServerId,
}

pub(crate) async fn bounded_json<T: serde::de::DeserializeOwned>(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<T> {
    let status = response.status();
    let headers = response.headers().clone();
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| Error::Unavailable("response interrupted".into()))?
    {
        if bytes.len() + chunk.len() > limit {
            return Err(Error::Invalid("oversized response".into()));
        }
        bytes.extend_from_slice(&chunk);
    }
    if !status.is_success() {
        return Err(response_error(status, &headers, &bytes));
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::Invalid("invalid response".into()))
}

impl PendingEnrollment {
    pub fn server_id(&self) -> ServerId {
        self.expected_server
    }
    pub async fn start_system_https(
        client: &reqwest::Client,
        base_url: Url,
        device_name: &str,
    ) -> Result<Self> {
        let mut pending = Self::start(client, base_url, device_name).await?;
        pending.trust = ConnectionTrust::SystemHttps;
        Ok(pending)
    }
    pub async fn start(client: &reqwest::Client, base_url: Url, device_name: &str) -> Result<Self> {
        if base_url.scheme() != "https"
            || base_url.host_str().is_none()
            || !base_url.username().is_empty()
            || base_url.password().is_some()
            || base_url.query().is_some()
            || base_url.fragment().is_some()
            || base_url.path() != "/"
        {
            return Err(Error::Invalid(
                "enrollment requires an HTTPS server URL".into(),
            ));
        }
        let identity: Identity = library::decode_request(
            client.get(base_url.join("api/v1/identity").map_err(invalid_url)?),
        )
        .await?;
        let mut start: EnrollmentStart = library::decode_request(
            client
                .post(
                    base_url
                        .join("api/v1/enrollments/start")
                        .map_err(invalid_url)?,
                )
                .json(&collector_api_types::StartEnrollment {
                    device_name: device_name.into(),
                }),
        )
        .await?;
        let mut verification = base_url
            .join(&start.verification_url)
            .map_err(invalid_url)?;
        if verification.origin() != base_url.origin() {
            return Err(Error::Invalid(
                "Enrollment approval must stay on the trusted server".into(),
            ));
        }
        verification
            .query_pairs_mut()
            .append_pair("code", &start.user_code);
        start.verification_url = verification.to_string();
        Ok(Self {
            base_url,
            expected_server: identity.server_id,
            start,
            trust: ConnectionTrust::PinnedCertificate,
            pinned_pairing: None,
        })
    }

    pub fn pin(&mut self, mut pairing: Pairing) -> Result<()> {
        pairing.server_id = self.expected_server;
        pairing.lan_client()?;
        self.pinned_pairing = Some(pairing);
        Ok(())
    }
    pub fn client(&self) -> Result<reqwest::Client> {
        match self.trust {
            ConnectionTrust::SystemHttps => system_https_client(),
            ConnectionTrust::PinnedCertificate => self
                .pinned_pairing
                .as_ref()
                .ok_or_else(|| Error::Invalid("owner-provided certificate missing".into()))?
                .lan_client(),
        }
    }
    pub async fn status(&self, client: &reqwest::Client, cancel: bool) -> Result<EnrollmentView> {
        let action = if cancel { "cancel" } else { "status" };
        library::decode_request(
            client
                .post(
                    self.base_url
                        .join(&format!("api/v1/enrollments/{}/{action}", self.start.id))
                        .map_err(invalid_url)?,
                )
                .json(&collector_api_types::CompleteEnrollment {
                    completion_secret: self.start.completion_secret.clone(),
                }),
        )
        .await
    }
    pub async fn complete(self, client: &reqwest::Client) -> Result<EnrolledCredential> {
        let completed: collector_api_types::EnrollmentCompletion<Pairing> =
            library::decode_request(
                client
                    .post(
                        self.base_url
                            .join(&format!("api/v1/enrollments/{}/complete", self.start.id))
                            .map_err(invalid_url)?,
                    )
                    .json(&collector_api_types::CompleteEnrollment {
                        completion_secret: self.start.completion_secret.clone(),
                    }),
            )
            .await?;
        if completed.pairing.server_id != self.expected_server {
            return Err(Error::Invalid(
                "server identity changed during enrollment".into(),
            ));
        }
        if matches!(self.trust, ConnectionTrust::PinnedCertificate) {
            completed.pairing.lan_client()?;
            if self
                .pinned_pairing
                .as_ref()
                .is_some_and(|p| p.certificate_sha256 != completed.pairing.certificate_sha256)
            {
                return Err(Error::Invalid("Server certificate changed during enrollment; obtain fresh owner-provided trust".into()));
            }
        }
        let mut pairing = completed.pairing;
        // Enrollment authenticated this origin. Keep it first: a private curation
        // listener must not silently turn into the advertised public listener.
        let route = pairing
            .endpoints
            .iter()
            .find(|v| v.url.origin() == self.base_url.origin())
            .map_or(Route::Lan, |v| v.route);
        pairing
            .endpoints
            .retain(|v| v.url.origin() != self.base_url.origin());
        pairing.endpoints.insert(
            0,
            Endpoint {
                url: self.base_url.clone(),
                route,
                latency_ms: None,
                healthy: true,
            },
        );
        // Normal HTTPS enrollment authorizes this origin only. Advertised LAN
        // routes may use a different certificate and must not receive its token.
        if matches!(self.trust, ConnectionTrust::SystemHttps) {
            pairing.endpoints.truncate(1);
        }
        let enrolled = EnrolledCredential {
            user_id: Some(completed.issue.user_id),
            username: completed.issue.username,
            display_name: completed.issue.display_name,
            server_id: pairing.server_id,
            credential_id: completed.issue.device_id,
            credential: completed.issue.credential,
            expires_at: completed.issue.expires_at,
            pairing,
            trust: self.trust,
        };
        Ok(enrolled)
    }
}

#[derive(Clone)]
pub struct EnrolledClient {
    client: reqwest::Client,
    enrolled: std::sync::Arc<std::sync::RwLock<EnrolledCredential>>,
    renewal: std::sync::Arc<tokio::sync::Mutex<()>>,
}

impl EnrolledClient {
    pub const DEFAULT_RENEWAL_THRESHOLD: chrono::Duration = chrono::Duration::days(14);

    pub fn from_storage(storage: &dyn NativeCredentialStorage, key: ConnectionKey) -> Result<Self> {
        let enrolled = storage.load(key)?.ok_or(Error::Unauthenticated)?;
        if enrolled.user_id != Some(key.user_id) {
            return Err(Error::Invalid(
                "stored credential belongs to another account".into(),
            ));
        }
        Self::from_credential(enrolled, key.server_id)
    }
    /// Used only for the restartable conversion of actual server-keyed credentials.
    pub fn from_legacy_storage(
        storage: &dyn NativeCredentialStorage,
        server: ServerId,
    ) -> Result<Self> {
        Self::from_credential(
            storage.load_legacy(server)?.ok_or(Error::Unauthenticated)?,
            server,
        )
    }
    pub fn credential(&self) -> EnrolledCredential {
        self.read_enrolled()
    }
    pub(crate) fn read_enrolled(&self) -> EnrolledCredential {
        self.enrolled
            .read()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }
    pub fn needs_renewal(&self, threshold: chrono::Duration) -> bool {
        let enrolled = self.read_enrolled();
        let now = chrono::Utc::now();
        enrolled.expires_at > now && enrolled.expires_at <= now + threshold
    }
    /// Rotate the native credential and persist the replacement before updating
    /// in-memory state. If `storage.save` fails (for example, a locked OS keychain
    /// during background refresh), the previous credential remains valid until its
    /// original expiry so a later retry can rotate and save again.
    pub async fn renew(&self, storage: &dyn NativeCredentialStorage) -> Result<EnrolledCredential> {
        let _guard = self.renewal.lock().await;
        self.renew_locked(storage).await
    }
    pub async fn renew_if_needed(
        &self,
        storage: &dyn NativeCredentialStorage,
        threshold: chrono::Duration,
    ) -> Result<bool> {
        let now = chrono::Utc::now();
        let enrolled = self.read_enrolled();
        if enrolled.expires_at <= now {
            return Err(Error::CredentialRevoked);
        }
        if enrolled.expires_at > now + threshold {
            return Ok(false);
        }
        let _guard = self.renewal.lock().await;
        let now = chrono::Utc::now();
        let enrolled = self.read_enrolled();
        if enrolled.expires_at <= now {
            return Err(Error::CredentialRevoked);
        }
        if enrolled.expires_at > now + threshold {
            return Ok(false);
        }
        if let Some(user_id) = enrolled.user_id
            && let Some(stored) = storage.load(ConnectionKey {
                server_id: enrolled.server_id,
                user_id,
            })?
            && stored.server_id == enrolled.server_id
            && stored.credential_id == enrolled.credential_id
            && stored.expires_at > enrolled.expires_at
        {
            *self
                .enrolled
                .write()
                .unwrap_or_else(|poison| poison.into_inner()) = stored.clone();
            if stored.expires_at > now + threshold {
                return Ok(false);
            }
        }
        self.renew_locked(storage).await?;
        Ok(true)
    }
    async fn renew_locked(
        &self,
        storage: &dyn NativeCredentialStorage,
    ) -> Result<EnrolledCredential> {
        let enrolled = self.read_enrolled();
        if enrolled.expires_at <= chrono::Utc::now() {
            return Err(Error::CredentialRevoked);
        }
        let url = self.api_url("api/v1/security/native-devices/current/renew")?;
        let issue: collector_api_types::NativeCredentialIssue =
            library::decode_request(self.request(reqwest::Method::POST, url)?).await?;
        if issue.device_id != enrolled.credential_id
            || enrolled
                .user_id
                .is_some_and(|user_id| user_id != issue.user_id)
            || issue.credential.is_empty()
            || issue.expires_at <= chrono::Utc::now()
        {
            return Err(Error::Invalid("invalid credential renewal response".into()));
        }
        let updated = EnrolledCredential {
            user_id: Some(issue.user_id),
            username: issue.username,
            display_name: issue.display_name,
            server_id: enrolled.server_id,
            credential_id: issue.device_id,
            credential: issue.credential,
            expires_at: issue.expires_at,
            pairing: enrolled.pairing,
            trust: enrolled.trust,
        };
        storage.save(&updated)?;
        *self
            .enrolled
            .write()
            .unwrap_or_else(|poison| poison.into_inner()) = updated.clone();
        Ok(updated)
    }
    fn from_credential(enrolled: EnrolledCredential, server: ServerId) -> Result<Self> {
        if enrolled.server_id != server || enrolled.pairing.server_id != server {
            return Err(Error::Invalid(
                "stored credential belongs to another server".into(),
            ));
        }
        if enrolled.expires_at <= chrono::Utc::now() {
            return Err(Error::CredentialRevoked);
        }
        let client = credential_http_client(&enrolled)?;
        Ok(Self {
            client,
            enrolled: std::sync::Arc::new(std::sync::RwLock::new(enrolled)),
            renewal: std::sync::Arc::new(tokio::sync::Mutex::new(())),
        })
    }

    pub fn get(&self, url: Url) -> Result<reqwest::RequestBuilder> {
        self.request(reqwest::Method::GET, url)
    }

    pub fn request(&self, method: reqwest::Method, url: Url) -> Result<reqwest::RequestBuilder> {
        let enrolled = self.read_enrolled();
        if enrolled.expires_at <= chrono::Utc::now() {
            return Err(Error::CredentialRevoked);
        }
        if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
            return Err(Error::Invalid(
                "endpoint URL cannot contain credentials".into(),
            ));
        }

        let allowed = enrolled.pairing.endpoints.iter().any(|endpoint| {
            endpoint.healthy
                && endpoint.url.scheme() == url.scheme()
                && endpoint.url.host_str() == url.host_str()
                && endpoint.url.port_or_known_default() == url.port_or_known_default()
        });
        if !allowed {
            return Err(Error::Invalid(
                "credentials may only be sent to an enrolled server endpoint".into(),
            ));
        }
        Ok(self
            .client
            .request(method, url)
            .bearer_auth(&enrolled.credential))
    }
}

fn credential_http_client(enrolled: &EnrolledCredential) -> Result<reqwest::Client> {
    match enrolled.trust {
        ConnectionTrust::PinnedCertificate => enrolled.pairing.lan_client(),
        ConnectionTrust::SystemHttps => system_https_client(),
    }
}
fn invalid_url(error: url::ParseError) -> Error {
    Error::Invalid(error.to_string())
}

fn client_error(error: reqwest::Error) -> Error {
    if error.is_timeout() {
        return Error::Unavailable(
            "Collector request timed out; retry when the connection is available.".into(),
        );
    }
    if error.is_connect() {
        Error::Unavailable("Could not establish an HTTPS connection to Collector. Check that the address resolves, the server is running, and its certificate is trusted. For a local self-signed certificate, obtain owner-provided trust material or install the server’s certificate in the system trust store.".into())
    } else if error.status() == Some(reqwest::StatusCode::UNAUTHORIZED) {
        Error::Unauthenticated
    } else if error.status() == Some(reqwest::StatusCode::FORBIDDEN) {
        Error::Forbidden
    } else if error.status() == Some(reqwest::StatusCode::CONFLICT) {
        Error::Conflict
    } else if error.status() == Some(reqwest::StatusCode::BAD_REQUEST)
        || error.status() == Some(reqwest::StatusCode::UNPROCESSABLE_ENTITY)
    {
        Error::Invalid("Collector rejected the submitted command".into())
    } else if error.status() == Some(reqwest::StatusCode::NOT_FOUND) {
        Error::NotFound
    } else {
        Error::Unavailable("Collector request failed".into())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Pairing {
    pub server_id: ServerId,
    pub certificate_pem: String,
    pub certificate_sha256: String,
    pub endpoints: Vec<Endpoint>,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Endpoint {
    #[schema(value_type = String)]
    pub url: Url,
    pub route: Route,
    pub latency_ms: Option<u32>,
    pub healthy: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    Lan,
    Tailnet,
    Public,
}
impl Pairing {
    /// Trust must arrive through authenticated enrollment or out-of-band fingerprint verification.
    pub fn lan_client(&self) -> Result<reqwest::Client> {
        if Digest::sha256(self.certificate_pem.as_bytes()).hex != self.certificate_sha256 {
            return Err(Error::Invalid(
                "pairing certificate fingerprint mismatch".into(),
            ));
        }
        let certificate = reqwest::Certificate::from_pem(self.certificate_pem.as_bytes())
            .map_err(|e| Error::Invalid(e.to_string()))?;
        reqwest::Client::builder()
            .https_only(true)
            .tls_built_in_root_certs(false)
            .add_root_certificate(certificate)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(std::time::Duration::from_secs(5))
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|e| Error::Unavailable(e.to_string()))
    }
    pub fn best_endpoint(&self, current: Option<&Url>) -> Option<&Endpoint> {
        let rank = |e: &Endpoint| (e.route != Route::Lan, e.latency_ms.unwrap_or(u32::MAX));
        let best = self
            .endpoints
            .iter()
            .filter(|e| e.healthy && e.url.scheme() == "https")
            .min_by_key(|e| rank(e))?;
        if let Some(current) = current.and_then(|url| {
            self.endpoints
                .iter()
                .find(|e| &e.url == url && e.healthy && e.url.scheme() == "https")
        }) && current.route == best.route
            && current
                .latency_ms
                .unwrap_or(u32::MAX)
                .saturating_sub(best.latency_ms.unwrap_or(u32::MAX))
                < 25
        {
            return Some(current);
        }
        Some(best)
    }
    pub fn add_verified_endpoint(&mut self, server_id: ServerId, endpoint: Endpoint) -> Result<()> {
        if server_id != self.server_id
            || endpoint.url.scheme() != "https"
            || endpoint.url.host_str().is_none()
            || !endpoint.url.username().is_empty()
            || endpoint.url.password().is_some()
        {
            return Err(Error::Invalid(
                "endpoint identity or scheme mismatch".into(),
            ));
        }
        if let Some(existing) = self.endpoints.iter_mut().find(|e| e.url == endpoint.url) {
            *existing = endpoint;
        } else {
            self.endpoints.push(endpoint);
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CacheEntry {
    pub server_id: ServerId,
    pub user_id: UserId,
    pub representation_id: RepresentationId,
    pub file_id: PackageFileId,
    pub digest: Digest,
    pub profile: Option<ConversionProfile>,
    pub bytes: u64,
    pub pinned: bool,
    pub last_used: u64,
    pub complete: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheKey {
    pub server_id: ServerId,
    pub user_id: UserId,
    pub representation_id: RepresentationId,
    pub file_id: PackageFileId,
    pub digest: Digest,
    pub profile: Option<ConversionProfile>,
}
impl CacheEntry {
    pub fn key(&self) -> CacheKey {
        CacheKey {
            server_id: self.server_id,
            user_id: self.user_id,
            representation_id: self.representation_id,
            profile: self.profile.clone(),
            file_id: self.file_id,
            digest: self.digest.clone(),
        }
    }
}
pub fn eviction_candidates(entries: &[CacheEntry], budget: u64) -> Vec<CacheKey> {
    let mut total = entries.iter().map(|e| e.bytes as u128).sum::<u128>();
    let mut candidates = entries.iter().filter(|e| !e.pinned).collect::<Vec<_>>();
    candidates.sort_by_key(|e| e.last_used);
    let mut result = Vec::new();
    for entry in candidates {
        if total <= budget as u128 {
            break;
        }
        total -= entry.bytes as u128;
        result.push(entry.key());
    }
    result
}

fn response_error(
    status: reqwest::StatusCode,
    headers: &reqwest::header::HeaderMap,
    bytes: &[u8],
) -> Error {
    let value = serde_json::from_slice::<serde_json::Value>(bytes).ok();
    let error = value.as_ref().and_then(|value| value.get("error"));
    let code = error
        .and_then(|error| error.get("code"))
        .and_then(|value| value.as_str());
    let message = error
        .and_then(|error| error.get("message"))
        .and_then(|value| value.as_str())
        .unwrap_or("Collector did not provide an error description");
    match code {
        Some("catalog_busy") => Error::CatalogBusy,
        Some("revision_conflict") => Error::Conflict,
        Some("idempotency_conflict") => Error::IdempotencyConflict,
        Some("command_in_progress") => Error::CommandInProgress,
        Some("cancellation_too_late") => Error::CancellationTooLate,
        Some("prepared_media_invalid") => Error::PreparedMediaInvalid,
        Some("recent_authentication_required") => Error::RecentAuthenticationRequired,
        Some("revoked_credential") => Error::CredentialRevoked,
        Some("expired_enrollment") => Error::EnrollmentExpired,
        Some("cancelled_enrollment") => Error::EnrollmentCancelled,
        Some("job_cancelled") => Error::JobCancelled,
        Some("last_administrator") => Error::LastAdministrator,
        Some("last_owner") => Error::LastOwner,
        Some("unknown_account") => Error::UnknownAccount,
        Some("default_reassignment_required") => Error::DefaultReassignmentRequired,
        Some("busy") => Error::Busy(message.into()),
        _ => match status {
            reqwest::StatusCode::UNAUTHORIZED => Error::Unauthenticated,
            reqwest::StatusCode::FORBIDDEN => Error::Forbidden,
            reqwest::StatusCode::NOT_FOUND => Error::NotFound,
            reqwest::StatusCode::TOO_MANY_REQUESTS => headers
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse().ok())
                .map(Error::RateLimited)
                .unwrap_or_else(|| {
                    Error::Unavailable(format!("Collector request rate limited: {message}"))
                }),
            reqwest::StatusCode::BAD_REQUEST | reqwest::StatusCode::UNPROCESSABLE_ENTITY => {
                Error::Invalid(message.into())
            }
            _ => Error::Unavailable(format!(
                "Collector request failed (HTTP {status}, {}): {message}",
                code.unwrap_or("unknown_error")
            )),
        },
    }
}

#[cfg(test)]
mod response_cause_tests {
    use super::*;
    #[test]
    fn error_codes_survive_shared_http_statuses_and_unknown_statuses_keep_the_message() {
        let headers = reqwest::header::HeaderMap::new();
        for (code, expected) in [
            ("revision_conflict", Error::Conflict),
            ("command_in_progress", Error::CommandInProgress),
            ("idempotency_conflict", Error::IdempotencyConflict),
            ("prepared_media_invalid", Error::PreparedMediaInvalid),
            ("cancellation_too_late", Error::CancellationTooLate),
        ] {
            let body = serde_json::to_vec(
                &serde_json::json!({"error":{"code":code,"message":"fixture cause"}}),
            )
            .unwrap();
            assert_eq!(
                response_error(reqwest::StatusCode::CONFLICT, &headers, &body),
                expected
            );
        }
        assert_eq!(
            response_error(
                reqwest::StatusCode::SERVICE_UNAVAILABLE,
                &headers,
                br#"{"error":{"code":"catalog_busy","message":"busy"}}"#
            ),
            Error::CatalogBusy
        );
        let outage = response_error(
            reqwest::StatusCode::SERVICE_UNAVAILABLE,
            &headers,
            br#"{"error":{"code":"unavailable","message":"Archive guard stopped reads"}}"#,
        );
        assert!(
            matches!(outage,Error::Unavailable(message) if message.contains("Archive guard stopped reads"))
        );
        assert!(matches!(
            response_error(reqwest::StatusCode::BAD_GATEWAY, &headers, b"not JSON"),
            Error::Unavailable(_)
        ));
        assert_eq!(
            response_error(
                reqwest::StatusCode::UNAUTHORIZED,
                &headers,
                br#"{"error":{"code":"revoked_credential"}}"#
            ),
            Error::CredentialRevoked
        );
        assert_eq!(
            response_error(reqwest::StatusCode::UNAUTHORIZED, &headers, b""),
            Error::Unauthenticated
        );
        assert_eq!(
            response_error(
                reqwest::StatusCode::GONE,
                &headers,
                br#"{"error":{"code":"expired_enrollment"}}"#
            ),
            Error::EnrollmentExpired
        );
        let mut headers = headers;
        headers.insert(reqwest::header::RETRY_AFTER, "17".parse().unwrap());
        assert_eq!(
            response_error(reqwest::StatusCode::TOO_MANY_REQUESTS, &headers, b""),
            Error::RateLimited(17)
        );
    }
}
