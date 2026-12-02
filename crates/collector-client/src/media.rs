//! Seekable, bounded authenticated media access. Construct and use on a worker.
use crate::EnrolledClient;
use collector_core::{Error, ItemId, RepresentationId, Result};
use reqwest::{StatusCode, header};
use std::{
    io::{self, Read, Seek, SeekFrom},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const CHUNK: usize = 256 * 1024;
#[derive(Clone, Default)]
pub struct MediaCancellation(Arc<AtomicBool>);
impl MediaCancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
    fn check(&self) -> io::Result<()> {
        if self.0.load(Ordering::Acquire) {
            Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "media cancelled",
            ))
        } else {
            Ok(())
        }
    }
}

pub struct RangeReader {
    target: collector_api_types::PlaybackTarget,
    client: EnrolledClient,
    route: crate::local_playback::MediaRoute,
    runtime: tokio::runtime::Runtime,
    url: url::Url,
    length: u64,
    etag: String,
    position: u64,
    buffer_start: u64,
    buffer: Vec<u8>,
    cancellation: MediaCancellation,
}
impl EnrolledClient {
    /// Blocking adapter for decoder workers; never call from an async runtime or UI thread.
    pub fn media_reader(
        &self,
        item: ItemId,
        representation: RepresentationId,
        file_index: usize,
        cancellation: MediaCancellation,
    ) -> Result<RangeReader> {
        // Each worker runtime owns its connection tasks. Sharing a pool with
        // another stopped/current-thread runtime can strand reused connections.
        // Trust and request policy still use the central client implementation.
        let worker_client = EnrolledClient {
            client: crate::credential_http_client(&self.read_enrolled())?,
            enrolled: self.enrolled.clone(),
            renewal: self.renewal.clone(),
        };
        let target = collector_api_types::PlaybackTarget {
            item_id: item,
            representation_id: representation,
            file_index,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| Error::Unavailable("media runtime unavailable".into()))?;
        cancellation.check().map_err(|_| Error::JobCancelled)?;
        let mut route = runtime.block_on(async {
            tokio::select! { result=worker_client.media_route()=>result,
                _=async {while !cancellation.is_cancelled() {tokio::time::sleep(Duration::from_millis(20)).await;}}=>Err(Error::JobCancelled)}
        })?;
        let url = runtime.block_on(async {tokio::select!{result=route.target(&worker_client,target.clone())=>result,_=async{while !cancellation.is_cancelled(){tokio::time::sleep(Duration::from_millis(20)).await;}}=>Err(Error::JobCancelled)}})?;
        let request = route.request(&worker_client, reqwest::Method::HEAD, url.clone())?;
        let response = runtime
            .block_on(cancellable(&cancellation, async {
                request
                    .send()
                    .await
                    .map_err(|_| io::Error::other("media metadata request failed"))
            }))
            .map_err(|error| {
                if error.kind() == io::ErrorKind::Interrupted {
                    Error::JobCancelled
                } else {
                    Error::Unavailable("media metadata request failed".into())
                }
            })?;
        if response.status() == StatusCode::UNAUTHORIZED {
            return Err(Error::CredentialRevoked);
        }
        if response.status() == StatusCode::FORBIDDEN {
            return Err(Error::Forbidden);
        }
        // A lost role answers as for missing media; either way it's final.
        if response.status() == StatusCode::NOT_FOUND {
            return Err(Error::NotFound);
        }
        if response.status() != StatusCode::OK {
            return Err(Error::Unavailable(format!(
                "Media metadata request failed (HTTP {})",
                response.status()
            )));
        }
        let length = response
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| Error::Unavailable("media length missing".into()))?;
        let etag = response
            .headers()
            .get(header::ETAG)
            .and_then(|v| v.to_str().ok())
            .filter(|s| s.starts_with('"') && s.ends_with('"'))
            .ok_or_else(|| Error::Unavailable("strong media validator missing".into()))?
            .to_owned();
        Ok(RangeReader {
            target,
            client: worker_client,
            route,
            runtime,
            url,
            length,
            etag,
            position: 0,
            buffer_start: 0,
            buffer: Vec::new(),
            cancellation,
        })
    }
}
impl Drop for RangeReader {
    fn drop(&mut self) {
        self.cancellation.cancel();
    }
}
impl RangeReader {
    pub fn is_local(&self) -> bool {
        self.route.local
    }
    pub fn length(&self) -> u64 {
        self.length
    }
    fn fetch(&mut self) -> io::Result<()> {
        match self.fetch_once() {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied && self.route.remote => {
                // A bounded grant eviction/restart is distinct from parent revocation.
                // Re-authorize the same target through control once; a real denial stops here.
                self.renew_remote_grant()?;
                self.fetch_once()
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::Other
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::ConnectionAborted
                ) =>
            {
                // Refresh trust after a network change or automatic certificate rotation.
                // Reuse only the exact immutable representation, never a public retry URL.
                let mut route = self
                    .runtime
                    .block_on(cancellable(&self.cancellation, async {
                        self.client
                            .media_route()
                            .await
                            .map_err(|error| io::Error::other(error.to_string()))
                    }))?;
                let url = self
                    .runtime
                    .block_on(cancellable(&self.cancellation, async {
                        route
                            .target(&self.client, self.target.clone())
                            .await
                            .map_err(|_| io::Error::other("media route unavailable"))
                    }))?;
                self.route = route;
                self.url = url;
                self.fetch_once()
            }
            Err(error) => Err(error),
        }
    }
    fn renew_remote_grant(&mut self) -> io::Result<()> {
        self.url = self
            .runtime
            .block_on(cancellable(&self.cancellation, async {
                self.route
                    .target(&self.client, self.target.clone())
                    .await
                    .map_err(media_control_error)
            }))?;
        Ok(())
    }
    fn fetch_once(&mut self) -> io::Result<()> {
        self.cancellation.check()?;
        if self.route.grant.as_ref().is_some_and(|grant| {
            grant.expires_at < chrono::Utc::now() + chrono::Duration::seconds(15)
        }) {
            self.renew_remote_grant()?;
        }
        let end = self
            .position
            .saturating_add(CHUNK as u64 - 1)
            .min(self.length - 1);
        let request = self
            .route
            .request(&self.client, reqwest::Method::GET, self.url.clone())
            .map_err(media_control_error)?
            .header(header::RANGE, format!("bytes={}-{}", self.position, end))
            .header(header::IF_RANGE, &self.etag);
        let position = self.position;
        let length = self.length;
        let etag = &self.etag;
        let bytes = self
            .runtime
            .block_on(cancellable(&self.cancellation, async {
                let mut response = request
                    .send()
                    .await
                    .map_err(|_| io::Error::other("media range request failed"))?;
                if matches!(
                    response.status(),
                    StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
                ) {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "media access revoked",
                    ));
                }
                if response.status() != StatusCode::PARTIAL_CONTENT {
                    return Err(io::Error::other(format!(
                        "Media range request failed (HTTP {})",
                        response.status()
                    )));
                }
                validate_range(
                    response.status(),
                    response.headers(),
                    position,
                    end,
                    length,
                    etag,
                )?;
                let wanted = usize::try_from(end - position + 1)
                    .map_err(|_| io::Error::other("range overflow"))?;
                let mut bytes = Vec::with_capacity(wanted);
                while let Some(chunk) = response
                    .chunk()
                    .await
                    .map_err(|_| io::Error::other("media read failed"))?
                {
                    if chunk.len() > wanted - bytes.len() {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "oversized media range",
                        ));
                    }
                    bytes.extend_from_slice(&chunk);
                }
                if bytes.len() != wanted {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "truncated media range",
                    ));
                }
                Ok(bytes)
            }))?;
        self.cancellation.check()?;
        self.buffer = bytes;
        self.buffer_start = self.position;
        Ok(())
    }
}
/// Dropping the in-flight HTTP future promptly aborts stalled headers/body reads.
async fn cancellable<T>(
    cancel: &MediaCancellation,
    future: impl std::future::Future<Output = io::Result<T>>,
) -> io::Result<T> {
    let bounded = tokio::time::timeout(Duration::from_secs(10), future);
    tokio::pin!(bounded);
    loop {
        cancel.check()?;
        tokio::select! {result=&mut bounded=>return result.map_err(|_|io::Error::new(io::ErrorKind::TimedOut,"media request timed out"))?,_=tokio::time::sleep(Duration::from_millis(20))=>{}}
    }
}
fn validate_range(
    status: StatusCode,
    headers: &header::HeaderMap,
    start: u64,
    end: u64,
    length: u64,
    etag: &str,
) -> io::Result<()> {
    let expected = format!("bytes {start}-{end}/{length}");
    if status != StatusCode::PARTIAL_CONTENT
        || headers
            .get(header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            != Some(expected.as_str())
        || headers.get(header::ETAG).and_then(|v| v.to_str().ok()) != Some(etag)
        || headers
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
            != Some(end - start + 1)
        || headers.contains_key(header::CONTENT_ENCODING)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "inconsistent media range response",
        ));
    }
    Ok(())
}
impl Read for RangeReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.cancellation.check()?;
        if out.is_empty() || self.position == self.length {
            return Ok(0);
        }
        if self.position < self.buffer_start
            || self.position >= self.buffer_start + self.buffer.len() as u64
        {
            self.fetch()?;
        }
        let offset = (self.position - self.buffer_start) as usize;
        let n = out.len().min(self.buffer.len() - offset);
        out[..n].copy_from_slice(&self.buffer[offset..offset + n]);
        self.position += n as u64;
        Ok(n)
    }
}
impl Seek for RangeReader {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.cancellation.check()?;
        let value = match from {
            SeekFrom::Start(n) => i128::from(n),
            SeekFrom::Current(n) => i128::from(self.position) + i128::from(n),
            SeekFrom::End(n) => i128::from(self.length) + i128::from(n),
        };
        if value < 0 || value > i128::from(self.length) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek outside media",
            ));
        }
        self.position = value as u64;
        Ok(self.position)
    }
}
fn media_control_error(error: collector_core::Error) -> io::Error {
    let kind = match error {
        collector_core::Error::Unauthenticated
        | collector_core::Error::Forbidden
        | collector_core::Error::CredentialRevoked => io::ErrorKind::PermissionDenied,
        collector_core::Error::NotFound => io::ErrorKind::NotFound,
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, format!("Media authorization request failed: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn range_validation_rejects_changed_ignored_or_inconsistent_responses() {
        let mut h = header::HeaderMap::new();
        h.insert(header::CONTENT_RANGE, "bytes 20-29/100".parse().unwrap());
        h.insert(header::CONTENT_LENGTH, "10".parse().unwrap());
        h.insert(header::ETAG, "\"frozen\"".parse().unwrap());
        assert!(validate_range(StatusCode::PARTIAL_CONTENT, &h, 20, 29, 100, "\"frozen\"").is_ok());
        for status in [
            StatusCode::OK,
            StatusCode::UNAUTHORIZED,
            StatusCode::RANGE_NOT_SATISFIABLE,
        ] {
            assert!(validate_range(status, &h, 20, 29, 100, "\"frozen\"").is_err());
        }
        assert!(
            validate_range(StatusCode::PARTIAL_CONTENT, &h, 20, 29, 101, "\"frozen\"").is_err()
        );
        assert!(
            validate_range(StatusCode::PARTIAL_CONTENT, &h, 20, 29, 100, "\"changed\"").is_err()
        );
        h.insert(header::CONTENT_LENGTH, "9".parse().unwrap());
        assert!(
            validate_range(StatusCode::PARTIAL_CONTENT, &h, 20, 29, 100, "\"frozen\"").is_err()
        );
    }
    #[test]
    fn cancellation_is_shared() {
        let cancel = MediaCancellation::default();
        let sibling = cancel.clone();
        sibling.cancel();
        assert_eq!(
            cancel.check().unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
    }
}

#[cfg(test)]
mod cancellation_tests {
    use super::*;
    #[tokio::test]
    async fn stalled_request_is_cancelled_before_its_timeout() {
        let cancel = MediaCancellation::default();
        let signal = cancel.clone();
        let start = std::time::Instant::now();
        let (result, ()) = tokio::join!(
            cancellable(&cancel, std::future::pending::<io::Result<()>>()),
            async move {
                tokio::time::sleep(Duration::from_millis(5)).await;
                signal.cancel();
            }
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert!(start.elapsed() < Duration::from_millis(200));
    }
}

#[cfg(test)]
mod control_error_tests {
    use super::*;
    #[test]
    fn renewal_permission_and_operational_failures_remain_distinct() {
        assert_eq!(
            media_control_error(Error::Forbidden).kind(),
            io::ErrorKind::PermissionDenied
        );
        let failure =
            media_control_error(Error::Unavailable("authorization server timed out".into()));
        assert_eq!(failure.kind(), io::ErrorKind::Other);
        assert!(failure.to_string().contains("timed out"));
        assert_eq!(
            media_control_error(Error::NotFound).kind(),
            io::ErrorKind::NotFound
        );
    }
}
