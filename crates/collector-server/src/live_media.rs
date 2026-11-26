//! Bounded HTTP streaming shared by the live audio and DVD paths.
use super::*;
use collector_providers::LiveEncoder;
use std::{io, sync::Mutex, time::Duration};
use tokio::sync::mpsc;

#[derive(Default)]
pub(crate) struct LiveSlots(Mutex<std::collections::HashMap<String, usize>>);
pub(crate) struct Lease(Arc<LiveSlots>, String);
impl LiveSlots {
    pub(crate) fn acquire(
        self: &Arc<Self>,
        client: String,
        total: usize,
        per_client: usize,
    ) -> collector_core::Result<Lease> {
        let mut slots = self
            .0
            .lock()
            .map_err(|_| Error::Unavailable("Live media admission unavailable".into()))?;
        if slots.values().sum::<usize>() >= total
            || slots.get(&client).copied().unwrap_or(0) >= per_client
        {
            return Err(Error::RateLimited(1));
        }
        *slots.entry(client.clone()).or_default() += 1;
        Ok(Lease(self.clone(), client))
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        if let Ok(mut slots) = self.0.0.lock()
            && let Some(count) = slots.get_mut(&self.1)
        {
            *count -= 1;
            if *count == 0 {
                slots.remove(&self.1);
            }
        }
    }
}

pub(crate) fn client_key(headers: &HeaderMap) -> collector_core::Result<String> {
    let credential = browser_session_cookie(headers)
        .or_else(|| {
            headers
                .get(header::AUTHORIZATION)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.strip_prefix("Bearer "))
        })
        .ok_or(Error::Unauthenticated)?;
    Ok(Digest::sha256(credential.as_bytes()).hex)
}

pub(crate) async fn response(
    mut encoder: LiveEncoder,
    lease: impl Send + 'static,
    builder: axum::http::response::Builder,
    startup_error: &'static str,
    recheck: impl Fn() -> ApiResult<()> + Send + Sync + 'static,
) -> ApiResult<Response> {
    let recheck = Arc::new(recheck);
    let (send, mut receive) = mpsc::channel::<io::Result<axum::body::Bytes>>(2);
    tokio::spawn(async move {
        let _lease = lease;
        let recheck = async {
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                let recheck = recheck.clone();
                let result = tokio::task::spawn_blocking(move || recheck()).await;
                if !matches!(result, Ok(Ok(()))) {
                    return Err(io::Error::other("live media access ended"));
                }
            }
        };
        let stream = async {
            loop {
                let mut buf = vec![0; 32768];
                let read =
                    tokio::time::timeout(Duration::from_secs(30), encoder.read(&mut buf)).await??;
                if read == 0 {
                    return tokio::time::timeout(Duration::from_secs(5), encoder.finish()).await?;
                }
                buf.truncate(read);
                tokio::time::timeout(Duration::from_secs(30), send.send(Ok(buf.into())))
                    .await?
                    .map_err(io::Error::other)?;
            }
        };
        let result = tokio::select! {
            _ = send.closed() => { encoder.stop().await; return; },
            result = recheck => result,
            result = stream => result,
            _ = tokio::time::sleep(Duration::from_secs(6 * 3600)) => Err(io::Error::other("live media time limit")),
        };
        if let Err(error) = result {
            encoder.stop().await;
            tracing::warn!(%error, "live media ended before completion");
            let _ = tokio::time::timeout(Duration::from_secs(2), send.send(Err(error))).await;
        }
    });
    let first = match tokio::time::timeout(Duration::from_secs(15), receive.recv()).await {
        Ok(Some(Ok(bytes))) => bytes,
        _ => {
            return Err(Error::Unavailable(startup_error.into()).into());
        }
    };
    let body =
        futures_util::stream::unfold((Some(first), receive), |(first, mut receive)| async move {
            match first {
                Some(bytes) => Some((Ok(bytes), (None, receive))),
                None => receive.recv().await.map(|result| (result, (None, receive))),
            }
        });
    builder
        .body(Body::from_stream(body))
        .map_err(|e| Error::Storage(e.to_string()).into())
}
