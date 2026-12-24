//! Size-limited LRU conversion cache for untagged converted audio tracks.
pub mod coordinator;
pub mod encode;
mod index;
pub mod prefetch;
pub mod progressive;
pub mod store;

pub use coordinator::{
    AcquireOutcome, AudioCacheCoordinator, ConversionPriority, CoordinatorLimits,
    ExternalForegroundGuard, ProducerContext,
};
pub use encode::{
    CacheSourceOpener, OpenCheckpoint, PcmSource, acquire_converted,
    acquire_converted_with_clear_gen,
};
pub use prefetch::{AudioPrefetchWorker, PrefetchJob};
pub use progressive::{
    InterestTracker, OffsetWaitOutcome, ProgressSnapshot, ProgressStatus, ProgressiveReader,
    ProgressiveWriter,
};
pub use store::{AudioCacheStore, PinnedCacheEntry, TempCacheFile};
