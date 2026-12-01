use crate::rate_limit::*;
use crate::routes::*;
use crate::runtime::*;
use crate::*;

#[cfg(test)]
mod entry_retry_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_deletion_left_unfinished_is_tried_soon_then_less_often() {
        let (one, two) = (collector_core::ItemId::new(), collector_core::ItemId::new());
        let start = Instant::now();
        let mut retries = EntryRetries::default();
        // Newly seen: tried at once.
        assert_eq!(retries.due(&[one], start), vec![one]);
        retries.failed(one, start);
        assert!(retries.due(&[one], start).is_empty());
        assert_eq!(retries.due(&[one], start + CLEANUP_INTERVAL), vec![one]);
        // Each failure doubles the wait, up to the longest.
        let mut now = start;
        for _ in 0..20 {
            retries.failed(one, now);
            now += ENTRY_RETRY_MAX;
        }
        retries.failed(one, now);
        assert!(
            retries
                .due(&[one], now + ENTRY_RETRY_MAX - Duration::from_secs(1))
                .is_empty()
        );
        // Another deletion left meanwhile doesn't wait for it.
        assert_eq!(retries.due(&[one, two], now), vec![two]);
        // Once settled, or gone from the saved list, it is forgotten.
        retries.settled(two);
        assert_eq!(retries.due(&[two], now), vec![two]);
        assert!(retries.due(&[], now).is_empty());
        assert_eq!(retries.due(&[one], now), vec![one]);
    }
}

#[cfg(test)]
mod security_tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TestRateClock(AtomicU64);

    impl RateLimitClock for TestRateClock {
        fn monotonic_millis(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    #[test]
    fn authentication_buckets_have_deterministic_window_boundaries() {
        let clock = Arc::new(TestRateClock(AtomicU64::new(0)));
        let limits = RateLimits::new(clock.clone());
        for _ in 0..10 {
            limits.check_authentication("owner", "192.0.2.1").unwrap();
        }
        assert!(matches!(
            limits.check_authentication("owner", "192.0.2.2"),
            Err(Error::RateLimited(60))
        ));
        clock.0.store(59_999, Ordering::SeqCst);
        assert!(matches!(
            limits.check_authentication("owner", "192.0.2.2"),
            Err(Error::RateLimited(60))
        ));
        limits.check_authentication("recent", "192.0.2.3").unwrap();
        clock.0.store(60_000, Ordering::SeqCst);
        limits.check_authentication("owner", "192.0.2.2").unwrap();
        for _ in 0..9 {
            limits.check_authentication("recent", "192.0.2.3").unwrap();
        }
        assert!(matches!(
            limits.check_authentication("recent", "192.0.2.4"),
            Err(Error::RateLimited(60))
        ));
    }

    #[test]
    fn authentication_alias_flood_is_throttled_without_retaining_rejected_identities() {
        let clock = Arc::new(TestRateClock(AtomicU64::new(0)));
        let limits = RateLimits::new(clock.clone());
        for index in 0..30 {
            limits
                .check_authentication(&format!("account-{index}"), "busy-peer")
                .unwrap();
        }
        assert!(matches!(
            limits.check_authentication("another-account", "busy-peer"),
            Err(Error::RateLimited(60))
        ));
        for index in 30..100 {
            limits
                .check_authentication(&format!("account-{index}"), &format!("peer-{index}"))
                .unwrap();
        }
        for index in 0..1000 {
            assert!(matches!(
                limits.check_authentication(
                    &format!("rejected-account-{index}"),
                    &format!("rejected-peer-{index}")
                ),
                Err(Error::RateLimited(60))
            ));
        }
        {
            let state = limits.state.lock().unwrap();
            assert_eq!(state.global.len(), 100);
            assert_eq!(state.accounts.len(), 100);
            assert!(state.peers.len() <= 100);
        }
        clock.0.store(59_999, Ordering::SeqCst);
        assert!(matches!(
            limits.check_authentication("new-account", "new-peer"),
            Err(Error::RateLimited(60))
        ));
        clock.0.store(60_000, Ordering::SeqCst);
        limits
            .check_authentication("new-account", "new-peer")
            .unwrap();
        let state = limits.state.lock().unwrap();
        assert_eq!(state.global.len(), 1);
        assert_eq!(state.accounts.len(), 1);
        assert_eq!(state.peers.len(), 1);
    }

    #[test]
    fn enrollment_and_poll_alias_floods_bound_state_and_reclaim_expired_buckets() {
        let clock = Arc::new(TestRateClock(AtomicU64::new(0)));
        let limits = RateLimits::new(clock.clone());
        for index in 0..8 {
            limits
                .check_enrollment("account", &format!("peer-{index}"))
                .unwrap();
        }
        assert!(matches!(
            limits.check_enrollment("account", "different-peer"),
            Err(Error::RateLimited(60))
        ));
        for index in 0..15 {
            limits
                .check_enrollment(&format!("account-{index}"), "busy-peer")
                .unwrap();
        }
        assert!(matches!(
            limits.check_enrollment("another-account", "busy-peer"),
            Err(Error::RateLimited(60))
        ));
        for index in 23..50 {
            limits
                .check_enrollment(&format!("account-{index}"), &format!("peer-{index}"))
                .unwrap();
        }
        for _ in 0..120 {
            limits.check_enrollment_poll("busy-poll-peer").unwrap();
        }
        assert!(matches!(
            limits.check_enrollment_poll("busy-poll-peer"),
            Err(Error::RateLimited(60))
        ));
        for index in 120..600 {
            limits
                .check_enrollment_poll(&format!("poll-peer-{index}"))
                .unwrap();
        }
        for index in 0..1000 {
            assert!(matches!(
                limits.check_enrollment(
                    &format!("rejected-account-{index}"),
                    &format!("rejected-peer-{index}")
                ),
                Err(Error::RateLimited(60))
            ));
            assert!(matches!(
                limits.check_enrollment_poll(&format!("rejected-poll-peer-{index}")),
                Err(Error::RateLimited(60))
            ));
        }
        {
            let state = limits.state.lock().unwrap();
            assert_eq!(state.enrollment_global.len(), 50);
            assert!(state.enrollment_peers.len() <= 50);
            assert!(state.enrollment_accounts.len() <= 50);
            assert_eq!(state.enrollment_polls.len(), 600);
            assert!(state.enrollment_poll_peers.len() <= 600);
        }
        clock.0.store(60_000, Ordering::SeqCst);
        limits.check_enrollment("new-account", "new-peer").unwrap();
        limits.check_enrollment_poll("new-poll-peer").unwrap();
        let state = limits.state.lock().unwrap();
        assert_eq!(state.enrollment_global.len(), 1);
        assert_eq!(state.enrollment_peers.len(), 1);
        assert_eq!(state.enrollment_accounts.len(), 1);
        assert_eq!(state.enrollment_polls.len(), 1);
        assert_eq!(state.enrollment_poll_peers.len(), 1);
    }

    #[test]
    fn origin_normalization_rejects_non_origin_serializations() {
        assert_eq!(
            normalized_configured_origin("https://EXAMPLE.com:443"),
            Some("https://example.com".into())
        );
        assert_eq!(
            normalized_origin_header("https://example.com"),
            Some("https://example.com".into())
        );
        assert_eq!(normalized_origin_header("https://example.com/"), None);
        assert_eq!(normalized_origin_header("null"), None);
    }
}

#[cfg(test)]
mod playback_read_tests {
    use super::*;
    use std::io::{self, Cursor, Read, Seek};
    struct NoTail {
        inner: Cursor<Vec<u8>>,
    }
    impl Read for NoTail {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.inner.position() >= 8 {
                return Err(io::Error::other("tail must not be read"));
            }
            let n = buf.len().min((8 - self.inner.position()) as usize);
            self.inner.read(&mut buf[..n])
        }
    }
    impl Seek for NoTail {
        fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
            self.inner.seek(pos)
        }
    }
    #[tokio::test]
    async fn playback_range_never_verifies_or_reads_the_unrequested_tail() {
        let resource = MediaResource {
            visibility: Visibility::Shared,
            reader: Box::new(NoTail {
                inner: Cursor::new(vec![7; 1024 * 1024]),
            }),
            length: 1024 * 1024,
            media_type: "audio/flac".into(),
            digest: Digest::sha256(b"different recorded bytes"),
            download_name: "track.flac".into(),
        };
        let mut headers = HeaderMap::new();
        headers.insert(header::RANGE, "bytes=0-7".parse().unwrap());
        let response = file_response(resource, headers)
            .await
            .map_err(|e| e.0)
            .unwrap();
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            axum::body::to_bytes(response.into_body(), 8)
                .await
                .unwrap()
                .as_ref(),
            &[7; 8]
        );
    }
    #[tokio::test]
    async fn truncated_playback_body_is_an_error_not_a_successful_short_file() {
        let resource = MediaResource {
            visibility: Visibility::Shared,
            reader: Box::new(Cursor::new(vec![7; 8])),
            length: 16,
            media_type: "audio/flac".into(),
            digest: Digest::sha256(b"recorded"),
            download_name: "track.flac".into(),
        };
        let response = file_response(resource, HeaderMap::new())
            .await
            .map_err(|e| e.0)
            .unwrap();
        assert_eq!(response.headers()[header::CONTENT_LENGTH], "16");
        assert!(
            axum::body::to_bytes(response.into_body(), 32)
                .await
                .is_err()
        );
    }
}

#[cfg(test)]
mod upload_failure_tests {
    use super::*;
    #[tokio::test]
    async fn dat_body_limits_are_distinct_from_interruption_and_accept_exact_bounds() {
        assert_eq!(dat_body(Body::from("1234"), 4).await.unwrap(), b"1234");
        assert_eq!(
            dat_body(Body::from("12345"), 4)
                .await
                .unwrap_err()
                .into_response()
                .status(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
        let body = Body::from_stream(futures_util::stream::iter(vec![
            Ok(axum::body::Bytes::from_static(b"12")),
            Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionReset,
                "fixture interruption",
            )),
        ]));
        let response = dat_body(body, 4).await.unwrap_err().into_response();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}

#[cfg(test)]
mod bearer_failure_tests {
    use super::*;
    #[test]
    fn operational_native_failure_cannot_be_hidden_by_browser_fallback() {
        let result = bearer_authentication(
            Err(Error::Storage("fixture credential query failed".into())),
            || panic!("storage failure tried a different credential kind"),
        );
        assert!(matches!(result, Err(Error::Storage(_))));
        let result =
            bearer_authentication(Err(Error::Unauthenticated), || Err(Error::Unauthenticated));
        assert!(matches!(result, Err(Error::Unauthenticated)));
    }
}

#[cfg(test)]
mod server_folder_presence_tests {
    use super::*;

    // Storage lists an import's server folder files only while they are
    // there, and removing files already gone says so instead of failing with
    // a filesystem error.
    #[test]
    fn server_folder_files_count_as_present_only_while_they_exist() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("drop");
        std::fs::create_dir_all(folder.join("Album")).unwrap();
        std::fs::write(folder.join("single.flac"), b"x").unwrap();
        let inboxes =
            std::collections::BTreeMap::from([("Music drop".to_string(), folder.clone())]);
        let id = ImportId::new();
        let source = |label: &str, name: &str| ImportSourceSummary {
            kind: ImportSourceKind::Inbox,
            label: Some(label.into()),
            package_name: name.into(),
        };
        assert!(inbox_package_present(
            &inboxes,
            id,
            &source("Music drop", "Album")
        ));
        assert!(inbox_package_present(
            &inboxes,
            id,
            &source("Music drop", "single.flac")
        ));
        // Removed by hand: gone.
        std::fs::remove_dir_all(folder.join("Album")).unwrap();
        assert!(!inbox_package_present(
            &inboxes,
            id,
            &source("Music drop", "Album")
        ));
        // An interrupted removal left its recovery folder: still there.
        std::fs::create_dir_all(folder.join(format!(".collector-cleanup-{id}/package"))).unwrap();
        assert!(inbox_package_present(
            &inboxes,
            id,
            &source("Music drop", "Album")
        ));
        assert!(!inbox_package_present(
            &inboxes,
            ImportId::new(),
            &source("Music drop", "Album")
        ));
        // A server folder no longer configured, or a name outside it.
        assert!(!inbox_package_present(
            &inboxes,
            id,
            &source("Old drop", "single.flac")
        ));
        for name in ["", ".", "..", "../drop", "a/b"] {
            assert!(!inbox_package_present(
                &inboxes,
                id,
                &source("Music drop", name)
            ));
        }
    }
}
