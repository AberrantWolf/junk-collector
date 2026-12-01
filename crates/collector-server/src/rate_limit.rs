use crate::*;

pub trait RateLimitClock: Send + Sync {
    fn monotonic_millis(&self) -> u64;
}

pub(crate) struct SystemRateLimitClock(Instant);

impl RateLimitClock for SystemRateLimitClock {
    fn monotonic_millis(&self) -> u64 {
        self.0.elapsed().as_millis().try_into().unwrap_or(u64::MAX)
    }
}

#[derive(Default)]
pub(crate) struct RateLimitState {
    pub(crate) global: VecDeque<u64>,
    pub(crate) peers: HashMap<String, VecDeque<u64>>,
    pub(crate) accounts: HashMap<String, VecDeque<u64>>,
    pub(crate) enrollment_global: VecDeque<u64>,
    pub(crate) enrollment_polls: VecDeque<u64>,
    pub(crate) enrollment_poll_peers: HashMap<String, VecDeque<u64>>,
    pub(crate) enrollment_peers: HashMap<String, VecDeque<u64>>,
    pub(crate) enrollment_accounts: HashMap<String, VecDeque<u64>>,
}

pub struct RateLimits {
    clock: Arc<dyn RateLimitClock>,
    pub(crate) state: Mutex<RateLimitState>,
}

impl Default for RateLimits {
    fn default() -> Self {
        Self::new(Arc::new(SystemRateLimitClock(Instant::now())))
    }
}

impl RateLimits {
    pub fn new(clock: Arc<dyn RateLimitClock>) -> Self {
        Self {
            clock,
            state: Mutex::new(RateLimitState::default()),
        }
    }

    pub(crate) fn check_authentication(&self, account: &str, peer: &str) -> Result<()> {
        const WINDOW_MILLIS: u64 = 60_000;
        const GLOBAL_LIMIT: usize = 100;
        const PEER_LIMIT: usize = 30;
        const ACCOUNT_LIMIT: usize = 10;
        let now = self.clock.monotonic_millis();
        let mut state = lock_rate(&self.state)?;
        purge(&mut state.global, now, WINDOW_MILLIS);
        purge_buckets(&mut state.peers, now, WINDOW_MILLIS);
        let account_key = Digest::sha256(account.trim().as_bytes()).hex;
        purge_buckets(&mut state.accounts, now, WINDOW_MILLIS);
        if state.global.len() >= GLOBAL_LIMIT
            || state
                .peers
                .get(peer)
                .is_some_and(|values| values.len() >= PEER_LIMIT)
            || state
                .accounts
                .get(&account_key)
                .is_some_and(|values| values.len() >= ACCOUNT_LIMIT)
        {
            return Err(Error::RateLimited(60));
        }
        state.global.push_back(now);
        state
            .peers
            .entry(peer.to_owned())
            .or_default()
            .push_back(now);
        state
            .accounts
            .entry(account_key)
            .or_default()
            .push_back(now);
        Ok(())
    }

    pub(crate) fn check_enrollment_poll(&self, peer: &str) -> Result<()> {
        let now = self.clock.monotonic_millis();
        let mut state = lock_rate(&self.state)?;
        purge(&mut state.enrollment_polls, now, 60_000);
        purge_buckets(&mut state.enrollment_poll_peers, now, 60_000);
        if state.enrollment_polls.len() >= 600
            || state
                .enrollment_poll_peers
                .get(peer)
                .is_some_and(|v| v.len() >= 120)
        {
            return Err(Error::RateLimited(60));
        }
        state.enrollment_polls.push_back(now);
        state
            .enrollment_poll_peers
            .entry(peer.to_owned())
            .or_default()
            .push_back(now);
        Ok(())
    }
    pub(crate) fn check_enrollment(&self, account: &str, peer: &str) -> Result<()> {
        const WINDOW_MILLIS: u64 = 60_000;
        const GLOBAL_LIMIT: usize = 50;
        const PEER_LIMIT: usize = 15;
        const ACCOUNT_LIMIT: usize = 8;
        let now = self.clock.monotonic_millis();
        let mut state = lock_rate(&self.state)?;
        purge(&mut state.enrollment_global, now, WINDOW_MILLIS);
        purge_buckets(&mut state.enrollment_peers, now, WINDOW_MILLIS);
        let account_key = Digest::sha256(account.trim().as_bytes()).hex;
        purge_buckets(&mut state.enrollment_accounts, now, WINDOW_MILLIS);
        if state.enrollment_global.len() >= GLOBAL_LIMIT
            || state
                .enrollment_peers
                .get(peer)
                .is_some_and(|values| values.len() >= PEER_LIMIT)
            || state
                .enrollment_accounts
                .get(&account_key)
                .is_some_and(|values| values.len() >= ACCOUNT_LIMIT)
        {
            return Err(Error::RateLimited(60));
        }
        state.enrollment_global.push_back(now);
        state
            .enrollment_peers
            .entry(peer.to_owned())
            .or_default()
            .push_back(now);
        state
            .enrollment_accounts
            .entry(account_key)
            .or_default()
            .push_back(now);
        Ok(())
    }
}

pub(crate) fn lock_rate<T>(mutex: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>> {
    mutex
        .lock()
        .map_err(|_| Error::Unavailable("authentication rate limiter unavailable".into()))
}

pub(crate) fn purge(values: &mut VecDeque<u64>, now: u64, window: u64) {
    while values
        .front()
        .is_some_and(|value| now.saturating_sub(*value) >= window)
    {
        values.pop_front();
    }
}

pub(crate) fn purge_buckets(buckets: &mut HashMap<String, VecDeque<u64>>, now: u64, window: u64) {
    buckets.retain(|_, values| {
        purge(values, now, window);
        !values.is_empty()
    });
}
