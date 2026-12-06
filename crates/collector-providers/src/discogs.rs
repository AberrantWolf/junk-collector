//! Supplemental Discogs API adapter (`GET /releases/{id}`).
//! Provides release-level and track-level credits, labels, and dates alongside
//! MusicBrainz without fetching Discogs images or acting as a primary matcher.
use collector_app::{
    CatalogParserPort, ParsedCatalogSnapshot, ProcessingExecutionContext, ProviderPort,
    ProviderRequest, ProviderResponse, SnapshotRecord,
};
use collector_core::{Digest, Error, HashAlgorithm, RawJson, Result};
use collector_modules::music::{
    DISCOGS_ACQUIRE_OPERATION, DISCOGS_PROVIDER_ID, DISCOGS_SNAPSHOT_SCHEMA_VERSION, DiscogsQuery,
    DiscogsReleaseObservation, DiscogsTrackObservation, MetadataProviderOutcome, MusicCredit,
    MusicReleaseLabel, map_discogs_role, normalize_discogs_date, parse_discogs_track_positions,
    strip_discogs_disambiguation,
};
use reqwest::{
    StatusCode, Url,
    blocking::{Client, Response},
    header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue, RETRY_AFTER},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{
    collections::{BTreeSet, HashMap},
    io::Read,
    sync::Mutex,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant, SystemTime},
};

const MAX_JSON_BYTES: u64 = collector_core::MAX_DISCOGS_JSON_BYTES;
const MAX_ATTEMPTS: usize = 3;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);
const AUTHENTICATED_MIN_INTERVAL: Duration = Duration::from_millis(1100);
const ANONYMOUS_MIN_INTERVAL: Duration = Duration::from_millis(2500);
const LOW_QUOTA_BACKOFF: Duration = Duration::from_secs(5);
const SUCCESS_CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const NEGATIVE_CACHE_TTL: Duration = Duration::from_secs(60 * 60);
const DEFAULT_RETRY_DELAY: Duration = Duration::from_secs(2);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(60);
const READ_CHUNK_BYTES: usize = 64 * 1024;
const MAX_CACHE_ENTRIES: usize = 64;

#[derive(Clone)]
struct CachedDiscogsResponse {
    status: StatusCode,
    bytes: Vec<u8>,
    media_type: String,
    expires_at: SystemTime,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiscogsSnapshotEnvelope {
    schema_version: u16,
    query: DiscogsQuery,
    outcome: MetadataProviderOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    release: Option<DiscogsReleaseObservation>,
}

pub struct DiscogsProvider {
    client: Option<Client>,
    origin: Url,
    allow_private_for_tests: bool,
    token: Option<String>,
    auth_rejected: AtomicBool,
    minimum_interval: Duration,
    next_request: Mutex<Option<Instant>>,
    success_cache_ttl: Duration,
    negative_cache_ttl: Duration,
    cache: Mutex<HashMap<String, CachedDiscogsResponse>>,
}

impl DiscogsProvider {
    pub fn new(user_agent: &str, token: Option<&str>) -> Result<Self> {
        let origin = Url::parse("https://api.discogs.com")
            .map_err(|error| Error::Invalid(error.to_string()))?;
        let token = token
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(String::from);
        let interval = if token.is_some() {
            AUTHENTICATED_MIN_INTERVAL
        } else {
            ANONYMOUS_MIN_INTERVAL
        };
        Self::build(
            user_agent,
            token,
            origin,
            false,
            DEFAULT_TIMEOUT,
            interval,
            SUCCESS_CACHE_TTL,
            NEGATIVE_CACHE_TTL,
        )
    }

    #[cfg(any(test, debug_assertions))]
    pub fn with_test_origin(
        user_agent: &str,
        token: Option<&str>,
        origin: &str,
        timeout: Duration,
        minimum_interval: Duration,
    ) -> Result<Self> {
        let origin = Url::parse(origin).map_err(|error| Error::Invalid(error.to_string()))?;
        let token = token
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(String::from);
        Self::build(
            user_agent,
            token,
            origin,
            true,
            timeout,
            minimum_interval,
            SUCCESS_CACHE_TTL,
            NEGATIVE_CACHE_TTL,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        user_agent: &str,
        token: Option<String>,
        origin: Url,
        allow_private_for_tests: bool,
        timeout: Duration,
        minimum_interval: Duration,
        success_cache_ttl: Duration,
        negative_cache_ttl: Duration,
    ) -> Result<Self> {
        let ua = user_agent.trim();
        if ua.is_empty() || ua.len() > 256 || ua.chars().any(char::is_control) {
            return Err(Error::Invalid("invalid Discogs User-Agent".into()));
        }
        if let Some(ref value) = token
            && (value.len() > 256 || value.chars().any(char::is_control))
        {
            return Err(Error::Invalid("invalid Discogs token".into()));
        }
        let ua_owned = ua.to_owned();
        let client = thread::spawn(move || {
            let mut headers = HeaderMap::new();
            headers.insert(
                ACCEPT,
                HeaderValue::from_static("application/vnd.discogs.v2.discogs+json"),
            );
            Client::builder()
                .user_agent(ua_owned)
                .default_headers(headers)
                .timeout(timeout)
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .build()
        })
        .join()
        .map_err(|_| Error::Unavailable("Discogs client initialization panicked".into()))?
        .map_err(|error| Error::Storage(format!("discogs client setup failed: {error}")))?;
        Ok(Self {
            client: Some(client),
            origin,
            allow_private_for_tests,
            token,
            auth_rejected: AtomicBool::new(false),
            minimum_interval,
            next_request: Mutex::new(None),
            success_cache_ttl,
            negative_cache_ttl,
            cache: Mutex::new(HashMap::new()),
        })
    }

    fn release_url(&self, release_id: &str) -> Result<Url> {
        let mut url = self.origin.clone();
        url.set_path(&format!("/releases/{release_id}"));
        if !self.allow_private_for_tests && url.scheme() != "https" {
            return Err(Error::Unavailable(
                "production Discogs requests require HTTPS".into(),
            ));
        }
        Ok(url)
    }

    fn wait_turn(&self, ctx: &mut dyn ProcessingExecutionContext) -> Result<()> {
        loop {
            if ctx.cancellation_requested()? {
                return Err(Error::JobCancelled);
            }
            let wait = {
                let mut guard = self.next_request.lock().unwrap();
                let now = Instant::now();
                match *guard {
                    Some(until) if until > now => Some(until.duration_since(now)),
                    _ => {
                        *guard = Some(now + self.minimum_interval);
                        None
                    }
                }
            };
            match wait {
                Some(remaining) => thread::sleep(remaining.min(Duration::from_millis(200))),
                None => return Ok(()),
            }
        }
    }

    fn note_ratelimit_headers(&self, response: &Response) {
        let remaining = response
            .headers()
            .get("x-discogs-ratelimit-remaining")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u32>().ok());
        if let Some(rem) = remaining
            && rem <= 2
        {
            let mut guard = self.next_request.lock().unwrap();
            let backoff = Instant::now() + LOW_QUOTA_BACKOFF;
            if guard.is_none_or(|current| current < backoff) {
                *guard = Some(backoff);
            }
        }
    }

    fn send_with_retries(
        &self,
        url: &Url,
        ctx: &mut dyn ProcessingExecutionContext,
    ) -> Result<(StatusCode, Vec<u8>, String)> {
        let Some(ref token) = self.token else {
            return Err(Error::Unavailable(
                "Discogs requires an API token. Set providers.discogs_token in the server configuration and restart the server."
                    .into(),
            ));
        };
        if self.auth_rejected.load(Ordering::Relaxed) {
            return Err(collector_core::provider_auth_rejected(
                "Discogs rejected providers.discogs_token. Update the token and restart the server to resume.",
            ));
        }
        let client = self
            .client
            .as_ref()
            .ok_or_else(|| Error::Storage("discogs client unavailable".into()))?;
        let mut last_error = None;
        for attempt in 0..MAX_ATTEMPTS {
            self.wait_turn(ctx)?;
            let mut request = client.get(url.clone());
            let header = format!("Discogs token={token}");
            let value = HeaderValue::from_str(&header)
                .map_err(|_| Error::Invalid("invalid Discogs token header".into()))?;
            request = request.header(AUTHORIZATION, value);
            let response = match request.send() {
                Ok(resp) => resp,
                Err(error) => {
                    last_error = Some(format!("Discogs request failed: {error}"));
                    if attempt + 1 < MAX_ATTEMPTS {
                        sleep_cancellable(DEFAULT_RETRY_DELAY, ctx)?;
                        continue;
                    }
                    break;
                }
            };
            self.note_ratelimit_headers(&response);
            let status = response.status();
            if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
                let delay = retry_after_delay(&response).unwrap_or(DEFAULT_RETRY_DELAY);
                {
                    let mut guard = self.next_request.lock().unwrap();
                    let until = Instant::now() + delay;
                    if guard.is_none_or(|current| current < until) {
                        *guard = Some(until);
                    }
                }
                last_error = Some(format!("Discogs returned HTTP {}", status.as_u16()));
                if attempt + 1 < MAX_ATTEMPTS {
                    sleep_cancellable(delay, ctx)?;
                    continue;
                }
                break;
            }
            if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
                self.auth_rejected.store(true, Ordering::Relaxed);
                return Err(collector_core::provider_auth_rejected(
                    "Discogs rejected providers.discogs_token. Update the token and restart the server to resume.",
                ));
            }
            let media_type = response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("application/json")
                .to_owned();
            let bytes = read_bounded(response, MAX_JSON_BYTES, ctx)?;
            return Ok((status, bytes, media_type));
        }
        Err(Error::Unavailable(
            last_error.unwrap_or_else(|| "Discogs request failed".into()),
        ))
    }

    fn fetch(
        &self,
        query: &DiscogsQuery,
        ctx: &mut dyn ProcessingExecutionContext,
    ) -> Result<(StatusCode, Vec<u8>, String)> {
        let DiscogsQuery::ReleaseId {
            release_id,
            refresh,
            ..
        } = query;
        let url = self.release_url(release_id)?;
        let cache_key = url.as_str().to_owned();
        if !refresh {
            let guard = self.cache.lock().unwrap();
            if let Some(entry) = guard.get(&cache_key)
                && entry.expires_at > SystemTime::now()
            {
                return Ok((entry.status, entry.bytes.clone(), entry.media_type.clone()));
            }
        }
        let (status, bytes, media_type) = self.send_with_retries(&url, ctx)?;
        if status == StatusCode::OK || status == StatusCode::NOT_FOUND {
            let now = SystemTime::now();
            let ttl = if status == StatusCode::OK {
                self.success_cache_ttl
            } else {
                self.negative_cache_ttl
            };
            let mut guard = self.cache.lock().unwrap();
            guard.retain(|_, entry| entry.expires_at > now);
            while guard.len() >= MAX_CACHE_ENTRIES {
                if let Some(oldest_key) = guard
                    .iter()
                    .min_by_key(|(_, entry)| entry.expires_at)
                    .map(|(k, _)| k.clone())
                {
                    guard.remove(&oldest_key);
                } else {
                    break;
                }
            }
            guard.insert(
                cache_key,
                CachedDiscogsResponse {
                    status,
                    bytes: bytes.clone(),
                    media_type: media_type.clone(),
                    expires_at: now + ttl,
                },
            );
        }
        Ok((status, bytes, media_type))
    }
}

impl Drop for DiscogsProvider {
    fn drop(&mut self) {
        if let Some(client) = self.client.take() {
            let _ = thread::spawn(move || drop(client)).join();
        }
    }
}

impl ProviderPort for DiscogsProvider {
    fn acquire(
        &self,
        request: &ProviderRequest,
        execution: &mut dyn ProcessingExecutionContext,
    ) -> Result<ProviderResponse> {
        request.validate()?;
        if request.provider.0 != DISCOGS_PROVIDER_ID
            || request.operation.as_str() != DISCOGS_ACQUIRE_OPERATION
            || request.maximum_response_bytes > MAX_JSON_BYTES
        {
            return Err(Error::Invalid(
                "unsupported or oversized Discogs request".into(),
            ));
        }
        let query: DiscogsQuery = request.query.parse()?;
        query.validate()?;
        let (status, bytes, _media_type) = self.fetch(&query, execution)?;
        let envelope = match status {
            StatusCode::OK => {
                let release = parse_discogs_release_json(&bytes)?;
                DiscogsSnapshotEnvelope {
                    schema_version: DISCOGS_SNAPSHOT_SCHEMA_VERSION,
                    query,
                    outcome: MetadataProviderOutcome::Candidates,
                    release: Some(release),
                }
            }
            StatusCode::NOT_FOUND => DiscogsSnapshotEnvelope {
                schema_version: DISCOGS_SNAPSHOT_SCHEMA_VERSION,
                query,
                outcome: MetadataProviderOutcome::NoMatch,
                release: None,
            },
            other => {
                return Err(Error::Unavailable(format!(
                    "Discogs returned HTTP {}",
                    other.as_u16()
                )));
            }
        };
        let encoded = serde_json::to_vec(&envelope).map_err(|e| Error::Storage(e.to_string()))?;
        if encoded.len() as u64 > request.maximum_response_bytes {
            return Err(Error::Invalid("Discogs response exceeds byte limit".into()));
        }
        let digest = Digest::sha256(&encoded);
        let parsed_observation = RawJson::from_value(
            serde_json::to_value(&envelope).map_err(|e| Error::Storage(e.to_string()))?,
        );
        Ok(ProviderResponse {
            media_type: "application/json".into(),
            bytes: encoded,
            digest,
            parsed_observation,
            limitations: Vec::new(),
        })
    }
}

impl CatalogParserPort for DiscogsProvider {
    fn parse_snapshot(
        &self,
        record: &SnapshotRecord,
        reader: &mut dyn Read,
        cancelled: &mut dyn FnMut() -> Result<bool>,
    ) -> Result<ParsedCatalogSnapshot> {
        if cancelled()? {
            return Err(Error::JobCancelled);
        }
        if record.provider.0 != DISCOGS_PROVIDER_ID || record.media_type != "application/json" {
            return Err(Error::Invalid("snapshot is not Discogs JSON".into()));
        }
        let mut bytes = Vec::new();
        let mut buf = [0u8; READ_CHUNK_BYTES];
        loop {
            if cancelled()? {
                return Err(Error::JobCancelled);
            }
            let n = reader
                .read(&mut buf)
                .map_err(|e| Error::Storage(e.to_string()))?;
            if n == 0 {
                break;
            }
            if (bytes.len() + n) as u64 > MAX_JSON_BYTES {
                return Err(Error::Invalid("Discogs snapshot exceeds byte limit".into()));
            }
            bytes.extend_from_slice(&buf[..n]);
        }
        let digest = Digest {
            algorithm: HashAlgorithm::Sha256,
            hex: hex::encode(Sha256::digest(&bytes)),
        };
        if digest != record.digest {
            return Err(Error::Conflict);
        }
        let envelope: DiscogsSnapshotEnvelope =
            serde_json::from_slice(&bytes).map_err(|e| Error::Invalid(e.to_string()))?;
        if envelope.schema_version != DISCOGS_SNAPSHOT_SCHEMA_VERSION {
            return Err(Error::Invalid(format!(
                "unsupported Discogs snapshot schema {}",
                envelope.schema_version
            )));
        }
        let mut entries = Vec::new();
        if let Some(release) = &envelope.release {
            release.validate()?;
            entries.push(RawJson::from_value(
                serde_json::to_value(release).map_err(|e| Error::Storage(e.to_string()))?,
            ));
        }
        let parsed = ParsedCatalogSnapshot {
            observation: record.parsed_observation.clone(),
            entries,
        };
        parsed.validate()?;
        Ok(parsed)
    }
}

fn sleep_cancellable(duration: Duration, ctx: &mut dyn ProcessingExecutionContext) -> Result<()> {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        if ctx.cancellation_requested()? {
            return Err(Error::JobCancelled);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        thread::sleep(remaining.min(Duration::from_millis(200)));
    }
    Ok(())
}

fn retry_after_delay(response: &Response) -> Option<Duration> {
    let raw = response.headers().get(RETRY_AFTER)?.to_str().ok()?.trim();
    let seconds = raw.parse::<u64>().ok()?;
    Some(Duration::from_secs(seconds).min(MAX_RETRY_DELAY))
}

fn read_bounded(
    mut response: Response,
    limit: u64,
    ctx: &mut dyn ProcessingExecutionContext,
) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = [0u8; READ_CHUNK_BYTES];
    loop {
        if ctx.cancellation_requested()? {
            return Err(Error::JobCancelled);
        }
        let n = response
            .read(&mut buf)
            .map_err(|e| Error::Unavailable(format!("failed reading Discogs response: {e}")))?;
        if n == 0 {
            break;
        }
        if (out.len() + n) as u64 > limit {
            return Err(Error::Invalid("Discogs response exceeds byte limit".into()));
        }
        out.extend_from_slice(&buf[..n]);
    }
    Ok(out)
}

#[derive(Deserialize)]
struct RawDiscogsRelease {
    id: u64,
    #[serde(default)]
    master_id: Option<u64>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    artists: Vec<RawDiscogsArtist>,
    #[serde(default)]
    artists_sort: Option<String>,
    #[serde(default)]
    released: Option<String>,
    #[serde(default)]
    country: Option<String>,
    #[serde(default)]
    uri: Option<String>,
    #[serde(default)]
    labels: Vec<RawDiscogsLabel>,
    #[serde(default)]
    extraartists: Vec<RawDiscogsExtraArtist>,
    #[serde(default)]
    tracklist: Vec<RawDiscogsTrack>,
}

#[derive(Deserialize)]
struct RawDiscogsArtist {
    #[serde(default)]
    name: String,
    #[serde(default)]
    anv: Option<String>,
    #[serde(default)]
    join: Option<String>,
}

#[derive(Deserialize)]
struct RawDiscogsLabel {
    #[serde(default)]
    name: String,
    #[serde(default)]
    catno: Option<String>,
}

#[derive(Deserialize)]
struct RawDiscogsExtraArtist {
    #[serde(default)]
    id: Option<u64>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    anv: Option<String>,
    #[serde(default)]
    role: String,
    #[serde(default)]
    tracks: Option<String>,
}

#[derive(Deserialize)]
struct RawDiscogsTrack {
    #[serde(default)]
    position: String,
    #[serde(default)]
    type_: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    extraartists: Vec<RawDiscogsExtraArtist>,
    #[serde(default)]
    sub_tracks: Vec<RawDiscogsTrack>,
}

/// Parse a Discogs `/releases/{id}` JSON body into a validated `DiscogsReleaseObservation`.
pub fn parse_discogs_release_json(bytes: &[u8]) -> Result<DiscogsReleaseObservation> {
    let raw: RawDiscogsRelease = serde_json::from_slice(bytes)
        .map_err(|e| Error::Invalid(format!("invalid Discogs JSON: {e}")))?;
    if raw.id == 0 {
        return Err(Error::Invalid("Discogs release id must be non-zero".into()));
    }
    let title = clean_text(&raw.title)
        .ok_or_else(|| Error::Invalid("Discogs release missing title".into()))?;
    let artist_credit = format_discogs_artists(&raw.artists).or_else(|| {
        raw.artists_sort
            .as_deref()
            .and_then(clean_text)
            .map(|s| strip_discogs_disambiguation(&s))
    });
    let released = raw.released.as_deref().and_then(normalize_discogs_date);
    let country = raw.country.as_deref().and_then(clean_text);
    let uri = raw
        .uri
        .as_deref()
        .and_then(clean_text)
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"));

    let mut labels = Vec::new();
    let mut seen_labels = BTreeSet::new();
    for label in raw.labels {
        let Some(name) = clean_text(&label.name).map(|s| strip_discogs_disambiguation(&s)) else {
            continue;
        };
        let catno = label
            .catno
            .as_deref()
            .and_then(clean_text)
            .filter(|c| !c.eq_ignore_ascii_case("none"));
        let key = (
            name.to_ascii_lowercase(),
            catno.as_deref().unwrap_or("").to_ascii_lowercase(),
        );
        if seen_labels.insert(key) {
            labels.push(MusicReleaseLabel {
                name,
                catalog_number: catno,
                label_id: None,
            });
        }
    }

    // Flatten tracklist: skip headings, expand index sub_tracks.
    let mut tracks = Vec::new();
    collect_discogs_tracks(&raw.tracklist, &mut tracks);
    let track_positions: Vec<String> = tracks.iter().map(|t| t.position.clone()).collect();

    // Parse release-level extraartists; route those with valid `tracks` specs to matching tracks.
    // Never promote a track-scoped credit to album-wide when its track positions fail to match.
    let mut release_credits = Vec::new();
    for ea in &raw.extraartists {
        let built = parse_extra_artist_credits(ea);
        if built.is_empty() {
            continue;
        }
        let tracks_spec = ea.tracks.as_deref().map(str::trim).unwrap_or("");
        if tracks_spec.is_empty() {
            release_credits.extend(built);
        } else {
            let target_indices = parse_discogs_track_positions(tracks_spec, &track_positions);
            for idx in target_indices {
                if let Some(track) = tracks.get_mut(idx) {
                    track.credits.extend(built.clone());
                }
            }
        }
    }

    collector_modules::music::merge_music_credits(&mut release_credits);
    for track in &mut tracks {
        collector_modules::music::merge_music_credits(&mut track.credits);
    }

    let observation = DiscogsReleaseObservation {
        release_id: raw.id.to_string(),
        master_id: raw.master_id.filter(|id| *id > 0).map(|id| id.to_string()),
        title,
        artist_credit,
        released,
        country,
        uri,
        labels,
        credits: release_credits,
        tracks,
    };
    observation.validate()?;
    Ok(observation)
}

fn collect_discogs_tracks(items: &[RawDiscogsTrack], out: &mut Vec<DiscogsTrackObservation>) {
    for item in items {
        let kind = item.type_.trim().to_ascii_lowercase();
        if kind == "heading" {
            continue;
        }
        if kind == "index" && !item.sub_tracks.is_empty() {
            collect_discogs_tracks(&item.sub_tracks, out);
            continue;
        }
        let Some(title) = clean_text(&item.title) else {
            continue;
        };
        let position = clean_text(&item.position).unwrap_or_default();
        let mut credits = Vec::new();
        for ea in &item.extraartists {
            credits.extend(parse_extra_artist_credits(ea));
        }
        out.push(DiscogsTrackObservation {
            position,
            title,
            credits,
        });
    }
}

fn parse_extra_artist_credits(ea: &RawDiscogsExtraArtist) -> Vec<MusicCredit> {
    let raw_name = ea
        .anv
        .as_deref()
        .and_then(clean_text)
        .or_else(|| clean_text(&ea.name));
    let Some(name) = raw_name.map(|s| strip_discogs_disambiguation(&s)) else {
        return Vec::new();
    };
    let entity_id = ea
        .id
        .filter(|id| *id > 0)
        .map(|id| format!("discogs-artist:{id}"));
    // Discogs often packs multiple roles in one comma-separated string, e.g. "Producer, Mixed By",
    // while bracketed/parenthesized modifiers may contain commas, e.g. "Guitar [Acoustic, 12-String]".
    let roles = split_top_level_commas(&ea.role);
    if roles.is_empty() {
        return vec![MusicCredit {
            role: collector_modules::music::CreditRole::Other,
            name,
            sort_name: None,
            entity_id,
            detail: None,
        }];
    }
    roles
        .into_iter()
        .map(|role_str| {
            let (role, detail) = map_discogs_role(role_str);
            MusicCredit {
                role,
                name: name.clone(),
                sort_name: None,
                entity_id: entity_id.clone(),
                detail,
            }
        })
        .collect()
}

fn split_top_level_commas(input: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth_bracket = 0u32;
    let mut depth_paren = 0u32;
    let mut start = 0usize;
    for (idx, ch) in input.char_indices() {
        match ch {
            '[' => depth_bracket = depth_bracket.saturating_add(1),
            ']' => depth_bracket = depth_bracket.saturating_sub(1),
            '(' => depth_paren = depth_paren.saturating_add(1),
            ')' => depth_paren = depth_paren.saturating_sub(1),
            ',' if depth_bracket == 0 && depth_paren == 0 => {
                let piece = input[start..idx].trim();
                if !piece.is_empty() {
                    parts.push(piece);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = input[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

fn format_discogs_artists(artists: &[RawDiscogsArtist]) -> Option<String> {
    let mut out = String::new();
    for (idx, artist) in artists.iter().enumerate() {
        let name = artist
            .anv
            .as_deref()
            .and_then(clean_text)
            .or_else(|| clean_text(&artist.name))
            .map(|s| strip_discogs_disambiguation(&s));
        let Some(name) = name else { continue };
        out.push_str(&name);
        if idx + 1 < artists.len() {
            let join = artist.join.as_deref().map(str::trim).unwrap_or("");
            if join.is_empty() || join == "," {
                out.push_str(", ");
            } else {
                out.push(' ');
                out.push_str(join);
                out.push(' ');
            }
        }
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn clean_text(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.chars().take(2048).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use collector_modules::music::CreditRole;

    #[test]
    fn parses_discogs_release_with_headings_index_tracks_and_extraartists() {
        let body = br#"{
            "id": 249504,
            "master_id": 96559,
            "title": "OK Computer",
            "artists": [{"name": "Radiohead", "join": ""}],
            "released": "1997-06-00",
            "country": "UK",
            "uri": "https://www.discogs.com/release/249504-Radiohead-OK-Computer",
            "labels": [
                {"name": "Parlophone (2)", "catno": "CDNODATA 02"},
                {"name": "Parlophone (2)", "catno": "CDNODATA 02"},
                {"name": "Not On Label", "catno": "none"}
            ],
            "extraartists": [
                {"id": 111, "name": "Nigel Godrich (2)", "role": "Producer, Mixed By", "tracks": ""},
                {"id": 222, "name": "Chris Blair", "role": "Mastered By", "tracks": "A1 to A2"},
                {"id": 444, "name": "Ghost Engineer", "role": "Engineer", "tracks": "Z9"}
            ],
            "tracklist": [
                {"position": "", "type_": "heading", "title": "Side A"},
                {"position": "A1", "type_": "track", "title": "Airbag", "extraartists": [
                    {"id": 333, "name": "Jonny Greenwood", "role": "Guitar [Acoustic, 12-String], Keyboards"}
                ]},
                {"position": "A2", "type_": "index", "title": "Suite", "sub_tracks": [
                    {"position": "A2", "type_": "track", "title": "Paranoid Android"}
                ]},
                {"position": "B1", "type_": "track", "title": "Subterranean Homesick Alien"}
            ]
        }"#;
        let release = parse_discogs_release_json(body).unwrap();
        assert_eq!(release.release_id, "249504");
        assert_eq!(release.master_id.as_deref(), Some("96559"));
        assert_eq!(release.artist_credit.as_deref(), Some("Radiohead"));
        assert_eq!(release.released.as_deref(), Some("1997-06"));
        assert_eq!(release.country.as_deref(), Some("UK"));
        assert_eq!(release.labels.len(), 2);
        assert_eq!(release.labels[0].name, "Parlophone");
        assert_eq!(
            release.labels[0].catalog_number.as_deref(),
            Some("CDNODATA 02")
        );
        assert_eq!(release.labels[1].catalog_number, None);

        // Release-level credits: Producer + Mixed By for Nigel Godrich (disambiguation stripped)
        assert_eq!(release.credits.len(), 2);
        assert_eq!(release.credits[0].name, "Nigel Godrich");
        assert_eq!(release.credits[0].role, CreditRole::Producer);
        assert_eq!(release.credits[1].role, CreditRole::Mixer);

        // Tracklist: heading skipped, index flattened -> 3 real tracks
        assert_eq!(release.tracks.len(), 3);
        assert_eq!(release.tracks[0].title, "Airbag");
        assert_eq!(release.tracks[1].title, "Paranoid Android");
        assert_eq!(release.tracks[2].title, "Subterranean Homesick Alien");

        // A1 has Jonny Greenwood (merged Performer: Guitar [Acoustic, 12-String], Keyboards) + Chris Blair (range "A1 to A2")
        assert_eq!(release.tracks[0].credits.len(), 2);
        assert_eq!(release.tracks[0].credits[0].name, "Jonny Greenwood");
        assert_eq!(
            release.tracks[0].credits[0].detail.as_deref(),
            Some("Guitar [Acoustic, 12-String], Keyboards")
        );
        assert_eq!(release.tracks[0].credits[1].name, "Chris Blair");
        assert_eq!(release.tracks[1].credits.len(), 1);
        assert_eq!(release.tracks[1].credits[0].name, "Chris Blair");
        assert_eq!(release.tracks[1].credits[0].role, CreditRole::Mastering);
        assert!(release.tracks[2].credits.is_empty());
    }

    struct DummyExecution;
    impl ProcessingExecutionContext for DummyExecution {
        fn frozen_job(&self) -> &collector_app::FrozenJobInput {
            unreachable!("not used in Discogs auth tests")
        }
        fn cancellation_requested(&self) -> Result<bool> {
            Ok(false)
        }
        fn report_progress(&mut self, _phase: &str, _completed: u64, _total: u64) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn discogs_rejects_requests_without_token_and_pauses_after_401() {
        use std::io::Write;
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::AtomicUsize;

        // 1. Missing token fails immediately without touching the network.
        let unauthed = DiscogsProvider::with_test_origin(
            "junk-collector-test/0.1",
            None,
            "http://127.0.0.1:9",
            Duration::from_secs(2),
            Duration::from_millis(1),
        )
        .unwrap();
        let url = unauthed.release_url("249504").unwrap();
        let err = unauthed
            .send_with_retries(&url, &mut DummyExecution)
            .unwrap_err();
        assert!(err.to_string().contains("requires an API token"));

        // 2. Rejected token (HTTP 401) trips auth_rejected and stops subsequent calls.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let server_hits = hits.clone();
        let handle = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                server_hits.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(
                    b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                );
            }
        });

        let authed = DiscogsProvider::with_test_origin(
            "junk-collector-test/0.1",
            Some("bad-token"),
            &format!("http://{addr}"),
            Duration::from_secs(2),
            Duration::from_millis(1),
        )
        .unwrap();
        let url = authed.release_url("249504").unwrap();
        let first = authed
            .send_with_retries(&url, &mut DummyExecution)
            .unwrap_err();
        assert!(collector_core::is_provider_auth_rejected(
            &first.to_string()
        ));
        let second = authed
            .send_with_retries(&url, &mut DummyExecution)
            .unwrap_err();
        assert!(collector_core::is_provider_auth_rejected(
            &second.to_string()
        ));
        handle.join().unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }
}
