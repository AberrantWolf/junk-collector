//! Metadata authority and deterministic display resolution. Provider transport
//! belongs in adapters; this module consumes already-bounded observations.

mod maintenance;

mod acquisition;
mod health;
mod resolution;
mod review;
#[cfg(test)]
mod tests;
mod types;

pub(super) use std::cmp::Ordering;
pub(super) use std::collections::{BTreeMap, BTreeSet};
pub(super) use std::io::Read;

pub(super) use chrono::Utc;
pub(super) use collector_core::*;
pub(super) use serde::{Deserialize, Serialize};
pub(super) use sha2::{Digest as _, Sha256};

pub(super) use crate::{
    AssetState, CollectionService, CommandContext, CreateAssetCommand, FrozenAcquisitionJob,
    FrozenMetadataResolution, JobClaim, MetadataAuthorityRecord, Principal, ProcessingPort,
    ProviderRequest, SnapshotQuery, deterministic_inventory_uuid,
};

pub use health::*;
pub use resolution::*;
pub use types::*;
