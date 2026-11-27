//! Listing, renaming and permanently deleting whole collections.
//!
//! Who may do what is decided here. A collection's Owner may rename or delete
//! it. A server administrator may too, without a role in it, but only on a
//! listener where administration is reachable. People who can see a
//! collection but not manage it get it listed with the reason.
//!
//! A deletion happens in two steps. The store checks the request against
//! [`CollectionDeletionPolicy`] inside the transaction that deletes the
//! collection's records, using the caller's role and the facts read in that
//! same transaction, and answers as soon as that commits. Its folder is then
//! removed as background work ([`CollectionService::finish_collection_deletions`]).
use crate::*;
use std::collections::{BTreeMap, BTreeSet};

/// Cheap facts about one collection, read from the catalog and private
/// state. Nothing here reads stored files.
#[derive(Clone, Debug)]
pub struct CollectionFacts {
    pub collection: Collection,
    /// Entries shown in the library (not removed).
    pub entry_count: u64,
    /// Removed entries that could still be restored.
    pub removed_entry_count: u64,
    pub list_count: u64,
    /// Accounts with any role in the collection.
    pub member_count: u64,
}

/// More counts for the delete confirmation, read from rows only.
#[derive(Clone, Debug, Default)]
pub struct CollectionDeletionCounts {
    /// Imports of any state, with their history.
    pub import_count: u64,
    /// Saved FLAC or Opus copies beside the originals.
    pub extra_format_count: u64,
    /// Covers, photos, scans and documents.
    pub attachment_count: u64,
}

/// How much unfinished work a collection has, by kind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CollectionActivity {
    /// Imports started but not yet added or cancelled, including ones
    /// waiting for a decision.
    pub open_imports: u64,
    /// Imports of several folders at once that are still running.
    pub folder_imports: u64,
    /// Jobs over many entries (some may be in other collections).
    pub batches: u64,
    /// Other queued or running work for the collection or its entries.
    pub tasks: u64,
}

impl CollectionActivity {
    pub fn is_idle(&self) -> bool {
        *self == Self::default()
    }

    /// A sentence saying what is unfinished, or `None` when nothing is.
    pub fn blocking_reason(&self) -> Option<String> {
        let count = |n: u64, one: &str, many: &str| match n {
            0 => None,
            1 => Some(format!("1 {one}")),
            n => Some(format!("{n} {many}")),
        };
        let parts = [
            count(
                self.open_imports,
                "import that is not finished",
                "imports that are not finished",
            ),
            count(
                self.folder_imports,
                "import of several folders",
                "imports of several folders",
            ),
            count(
                self.batches,
                "task covering several entries",
                "tasks covering several entries",
            ),
            count(self.tasks, "task in progress", "tasks in progress"),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        if parts.is_empty() {
            return None;
        }
        let total = self.open_imports + self.folder_imports + self.batches + self.tasks;
        Some(format!(
            "This collection still has {}. Finish or cancel {} first.",
            parts.join(", "),
            if total == 1 { "it" } else { "them" }
        ))
    }
}

/// What kind of unfinished work blocks a deletion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CollectionWorkKind {
    /// One import (one set of original files).
    Import,
    /// An import of several folders started from Add.
    FolderImport,
    /// A task over many entries, such as making extra formats for several
    /// albums.
    Batch,
    /// Any other background task for the collection or one of its entries.
    Task,
}

/// Unfinished work, as the store reports it.
#[derive(Clone, Debug)]
pub struct CollectionWork {
    pub kind: CollectionWorkKind,
    pub id: String,
    /// Import phase, job kind or batch kind.
    pub detail: String,
    /// Folder name of an import, or the title of the entry a task is for.
    pub title: Option<String>,
    pub started_by: UserId,
    pub started_by_name: Option<String>,
    pub started_at: DateTime<Utc>,
    /// Cancelling was already asked for; it stops at the next safe point.
    pub stopping: bool,
    /// For a batch: every collection it covers.
    pub collections: Vec<CollectionId>,
    /// Running steps of a task that works through several tracks or files.
    pub steps: u64,
    /// For an import: its files were uploaded from a browser, so the only
    /// copy is the one held on the server until the import is added.
    pub uploaded: bool,
    /// For a task: a check another import or request also waits for.
    pub shared: bool,
    /// For a step of an extra-formats batch that is no longer running: the
    /// batch and who started it. The step is cancelled through that batch.
    pub via_batch: Option<(JobId, UserId)>,
    /// For a task: queued, not started yet.
    pub waiting: bool,
}

/// A deleted collection whose folder is still being removed.
#[derive(Clone, Debug)]
pub struct CollectionRemoval {
    pub collection_id: CollectionId,
    pub name: String,
    pub deleted_at: DateTime<Utc>,
    /// Accounts that were Owners when it was deleted.
    pub owners: Vec<UserId>,
    /// Where its leftover files are, relative to the archive: its folder
    /// under `collections/`, or `.purge/collection-<id>` once moved aside.
    pub location: String,
    /// The last error removing it, if the last attempt failed.
    pub failure: Option<String>,
    /// When the current failure began (it is reset when the error changes).
    pub failed_at: Option<DateTime<Utc>>,
    /// When removal was last tried.
    pub last_tried_at: Option<DateTime<Utc>>,
}

/// A record kept after a deletion, so a repeated request gets the same answer.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PurgedCollection {
    pub collection_id: CollectionId,
    pub name: String,
    pub deleted_entries: u64,
    /// Accounts that were Owners when it was deleted.
    pub owners: Vec<UserId>,
    /// The folder is still being removed in the background.
    pub files_pending: bool,
}

/// The caller's standing, read in the deleting transaction.
#[derive(Clone, Copy, Debug)]
pub struct CollectionAccess {
    pub role: Option<Role>,
    pub administrator: bool,
}

/// What a permanent deletion did.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CollectionDeletionResult {
    pub collection_id: CollectionId,
    pub name: String,
    /// Entries deleted, including removed ones.
    pub deleted_entries: u64,
    /// The collection is gone from every list and can't come back. Its
    /// folder is still being removed in the background.
    pub files_pending: bool,
}

/// Called by the store inside the transaction that deletes the collection's
/// records, with facts read in that same transaction.
pub trait CollectionDeletionPolicy {
    fn check(
        &self,
        facts: &CollectionFacts,
        activity: &CollectionActivity,
        access: CollectionAccess,
    ) -> Result<()>;
}

pub trait CollectionManagementPort: Send + Sync {
    /// Facts for collections ordered by id, at most `limit`.
    fn collection_facts(&self, limit: u32) -> Result<Vec<CollectionFacts>>;
    fn collection_fact(&self, collection: CollectionId) -> Result<CollectionFacts>;
    /// Every collection's record, without counts.
    fn all_collections(&self) -> Result<Vec<Collection>>;
    /// Unfinished work of every collection that has any, in one query.
    fn collection_activity(&self) -> Result<BTreeMap<CollectionId, CollectionActivity>>;
    fn collection_deletion_counts(
        &self,
        collection: CollectionId,
    ) -> Result<CollectionDeletionCounts>;
    /// The unfinished work that blocks deleting this collection.
    fn collection_work(&self, collection: CollectionId) -> Result<Vec<CollectionWork>>;
    /// Publish a new display name. The id, folder and contents stay the same.
    fn rename_collection(
        &self,
        expected: Revision,
        revision: CollectionNameRevision,
    ) -> Result<Collection>;
    /// Step one of a permanent deletion: if `policy` accepts, delete the
    /// collection's records and save the plan for removing its folder.
    /// `actor` is recorded in the security audit log.
    fn purge_collection(
        &self,
        collection: CollectionId,
        actor: UserId,
        policy: &dyn CollectionDeletionPolicy,
    ) -> Result<CollectionDeletionResult>;
    /// The record of a permanently deleted collection, if this id was one.
    fn purged_collection(&self, collection: CollectionId) -> Result<Option<PurgedCollection>>;
    /// Deleted collections whose folders are still being removed.
    fn collections_being_removed(&self) -> Result<Vec<CollectionRemoval>>;
    /// Step two: remove the folders of deleted collections. Stops early when
    /// `stop` says so; returns whether work remains.
    /// Each collection waits out its own retry delay after a failure unless
    /// `ignore_retry_delay`.
    fn finish_collection_purges(
        &self,
        stop: &dyn Fn() -> bool,
        ignore_retry_delay: bool,
    ) -> Result<bool>;
}

/// One collection as the Settings page shows it.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ManagedCollection {
    pub id: CollectionId,
    /// Send this back as `expected_revision` when renaming.
    pub revision: Revision,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub binding: CollectionBinding,
    /// The collection type's name for people, such as "Music". `None` when
    /// no type is assigned or its module is not installed.
    pub type_label: Option<String>,
    /// Entries shown in the library.
    pub entry_count: u64,
    /// Removed entries, which deletion also deletes.
    pub removed_entry_count: u64,
    pub list_count: u64,
    /// Accounts with any role in this collection. Only for people who may
    /// manage it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member_count: Option<u64>,
    /// The caller's own role, or `None` for an administrator without one.
    pub your_role: Option<Role>,
    /// The caller may rename and delete this collection (an Owner, or an
    /// administrator where administration is reachable).
    pub can_manage: bool,
    pub can_rename: bool,
    /// A delete would be accepted now, given the right name and entry count
    /// and a recent sign-in: the caller may manage it and nothing is
    /// unfinished.
    pub can_delete: bool,
    /// Pieces of unfinished work that block deleting it. Managers only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocking_work: Option<u64>,
    /// Why renaming is not possible, when `can_rename` is false.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rename_unavailable: Option<String>,
    /// Why deleting is not possible right now, when `can_delete` is false.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delete_unavailable: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ManagedCollections {
    pub collections: Vec<ManagedCollection>,
    /// Collections the caller deleted (or, as an administrator where
    /// administration is reachable, any) whose files are still being removed.
    pub being_removed: Vec<CollectionBeingRemoved>,
    /// More collections exist than were listed.
    pub truncated: bool,
}

/// A deleted collection whose folder the server is still removing.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CollectionBeingRemoved {
    pub collection_id: CollectionId,
    pub name: String,
    pub deleted_at: DateTime<Utc>,
    /// Set when the last attempt failed: what went wrong, in a sentence.
    /// The server keeps trying.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// The error itself, for administrators only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem_details: Option<String>,
    /// When the current problem began.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem_since: Option<DateTime<Utc>>,
    /// When the server last tried to remove the files.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_tried_at: Option<DateTime<Utc>>,
}

/// Unfinished work, as the person deleting a collection sees it.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CollectionBlocker {
    pub kind: CollectionWorkKind,
    /// Pass back with `kind` to cancel it.
    pub id: String,
    /// What it is, in a sentence.
    pub description: String,
    /// Folder or entry name. Left out for an administrator without a role
    /// in the collection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Username of the account that started it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_by: Option<String>,
    pub started_at: DateTime<Utc>,
    pub can_cancel: bool,
    /// Why it can't be cancelled from here, when `can_cancel` is false.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancel_unavailable: Option<String>,
}

/// Everything the delete confirmation needs.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CollectionDeletionPreview {
    pub collection_id: CollectionId,
    /// The name to type, exactly.
    pub name: String,
    /// The count to send back as `confirm_entry_count`.
    pub entry_count: u64,
    pub removed_entry_count: u64,
    pub list_count: u64,
    pub member_count: u64,
    pub import_count: u64,
    pub extra_format_count: u64,
    pub attachment_count: u64,
    /// Unfinished work; deletion is refused until this is empty.
    pub blockers: Vec<CollectionBlocker>,
    /// Set by a cancel request when the work had already finished or stopped.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    /// What deleting removes, in a sentence built from the counts above.
    pub summary: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RenameCollectionCommand {
    pub expected_revision: Revision,
    pub name: String,
}

/// The caller repeats what they were shown, so a stale or mistaken request
/// deletes nothing.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteCollectionCommand {
    /// The collection's current name, typed by the person.
    pub confirm_name: String,
    /// The `entry_count` the person was shown.
    pub confirm_entry_count: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CancelCollectionWorkCommand {
    pub kind: CollectionWorkKind,
    pub id: String,
}

const MANAGED_LIMIT: usize = 500;
pub const UNASSIGNED_TYPE: &str =
    "This collection's type has to be assigned before it can be renamed.";
const OWNER_ONLY: &str = "Only an Owner can rename or delete this collection.";

/// Owners may manage a collection; administrators may where administration
/// is reachable on the request's listener.
fn may_manage(role: Option<Role>, administrator: bool, administration: bool) -> bool {
    role == Some(Role::Owner) || (administrator && administration)
}

struct DeletionConfirmation<'a> {
    command: &'a DeleteCollectionCommand,
    authenticated: &'a AuthenticatedPrincipal,
    now: DateTime<Utc>,
    administration: bool,
}

impl CollectionDeletionPolicy for DeletionConfirmation<'_> {
    fn check(
        &self,
        facts: &CollectionFacts,
        activity: &CollectionActivity,
        access: CollectionAccess,
    ) -> Result<()> {
        // Cheapest refusals first, so nobody signs in again only to be told
        // something else is wrong.
        if !may_manage(access.role, access.administrator, self.administration) {
            return Err(Error::Forbidden);
        }
        if visible_collection_name(&self.command.confirm_name)
            != visible_collection_name(&facts.collection.name)
        {
            return Err(Error::Invalid(
                "Type the collection's name exactly as shown to delete it.".into(),
            ));
        }
        if let Some(reason) = activity.blocking_reason() {
            return Err(Error::Busy(reason));
        }
        if self.command.confirm_entry_count != facts.entry_count {
            // Entries were added or removed since the page was loaded.
            return Err(Error::Conflict);
        }
        self.authenticated.require_recent_at(self.now)
    }
}

/// What a removal failure means to a person, with the next step.
fn removal_problem(failure: &str) -> String {
    let lower = failure.to_lowercase();
    if lower.contains("removal plan can't be read") {
        "The server can't read its record of what to remove for this collection. An administrator needs to look at the server log.".into()
    } else if lower.contains("permission denied") || lower.contains("operation not permitted") {
        "The server can't remove some files in its storage folder. An administrator needs to check the folder's permissions.".into()
    } else if lower.contains("different filesystem") {
        "Some of its files are on a different disk or mount from the rest of the storage folder, which isn't supported. An administrator needs to move them back or remove them by hand.".into()
    } else if lower.contains("no space") {
        "The disk holding the storage folder is full. An administrator needs to free some space; removal then carries on by itself.".into()
    } else {
        "The server couldn't remove some of its files yet and keeps trying. If this lasts, an administrator should look at the server log.".into()
    }
}

fn deletion_summary(facts: &CollectionFacts, counts: &CollectionDeletionCounts) -> String {
    let count = |n: u64, one: &str, many: &str| {
        if n == 1 {
            format!("1 {one}")
        } else {
            format!("{n} {many}")
        }
    };
    let mut parts = vec![count(
        facts.entry_count + facts.removed_entry_count,
        "entry (removed ones included) with its originals",
        "entries (removed ones included) with their originals",
    )];
    for (n, one, many) in [
        (
            counts.import_count,
            "import with its stored files and history",
            "imports with their stored files and history",
        ),
        (counts.extra_format_count, "extra format", "extra formats"),
        (
            counts.attachment_count,
            "cover, photo, scan or document",
            "covers, photos, scans and documents",
        ),
        (facts.list_count, "list", "lists"),
    ] {
        if n > 0 {
            parts.push(count(n, one, many));
        }
    }
    format!(
        "Deleting removes {}, and everyone's access to it. This can't be undone.",
        parts.join(", ")
    )
}

fn task_description(kind: &str) -> &'static str {
    match kind {
        "import_staging" => "Copying files for an import",
        "import_analysis" => "Checking the files of an import",
        "import_publication" => "Adding an import to the library",
        "preservation_import" => "Adding uploaded files to an entry",
        "metadata_resolution"
        | "provider_acquisition"
        | "metadata_authority"
        | "digital_album_matching"
        | "digital_batch" => "Looking up names and covers",
        "music_derivative" | "music_derivative_batch" => "Making extra formats",
        "accuraterip_check" => "Checking discs with AccurateRip",
        "integrity_verification" | "processing_operation" => "Checking stored files",
        "game_catalog_scan" | "game_identification" => "Matching games against catalogs",
        "inbox_cleanup" => "Removing imported folders from a server folder",
        _ => "A background task",
    }
}

impl CollectionService {
    fn role_of(&self, actor: &Principal, collection: CollectionId) -> Result<Option<Role>> {
        match self.reader.role(actor.user_id, collection) {
            Ok(role) => Ok(Some(role)),
            Err(Error::Forbidden) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn require_manager(
        &self,
        actor: &Principal,
        collection: CollectionId,
        administration: bool,
    ) -> Result<Option<Role>> {
        let role = self.role_of(actor, collection)?;
        if !may_manage(role, actor.administrator, administration) {
            return Err(Error::Forbidden);
        }
        Ok(role)
    }

    /// Collections the caller can see or manage. Those they can't manage are
    /// listed with the reason. `administration` says whether administration
    /// is reachable on the request's listener.
    pub fn managed_collections(
        &self,
        actor: &Principal,
        administration: bool,
    ) -> Result<ManagedCollections> {
        let descriptors = self.modules.descriptors();
        let activity = self.management.collection_activity()?;
        let mut collections = Vec::new();
        for facts in self.management.collection_facts(u32::MAX)? {
            let role = self.role_of(actor, facts.collection.id)?;
            let manager = may_manage(role, actor.administrator, administration);
            if role.is_none() && !manager {
                continue;
            }
            let busy = activity
                .get(&facts.collection.id)
                .cloned()
                .unwrap_or_default();
            collections.push(self.managed(facts, role, manager, &busy, &descriptors));
        }
        // Sorted first, so the ones left out are the last by name.
        collections.sort_by(|left: &ManagedCollection, right| {
            collection_name_key(&left.name)
                .cmp(&collection_name_key(&right.name))
                .then(left.id.cmp(&right.id))
        });
        let truncated = collections.len() > MANAGED_LIMIT;
        collections.truncate(MANAGED_LIMIT);
        let being_removed = self
            .management
            .collections_being_removed()?
            .into_iter()
            .filter(|removal| {
                removal.owners.contains(&actor.user_id) || (actor.administrator && administration)
            })
            .map(|removal| CollectionBeingRemoved {
                collection_id: removal.collection_id,
                name: removal.name,
                deleted_at: removal.deleted_at,
                problem: removal.failure.as_deref().map(removal_problem),
                problem_details: removal
                    .failure
                    .filter(|_| actor.administrator && administration)
                    .map(|failure| format!("{failure} (in archive/{})", removal.location)),
                problem_since: removal.failed_at,
                last_tried_at: removal.last_tried_at,
            })
            .collect();
        Ok(ManagedCollections {
            collections,
            being_removed,
            truncated,
        })
    }

    fn managed(
        &self,
        facts: CollectionFacts,
        role: Option<Role>,
        manager: bool,
        activity: &CollectionActivity,
        descriptors: &[collector_modules::ModuleDescriptor],
    ) -> ManagedCollection {
        let type_label = match &facts.collection.binding {
            CollectionBinding::Assigned { module } => descriptors
                .iter()
                .find(|descriptor| &descriptor.id == module)
                .map(|descriptor| descriptor.collection_type_label.clone()),
            CollectionBinding::LegacyUnassigned => None,
        };
        let unassigned = matches!(
            facts.collection.binding,
            CollectionBinding::LegacyUnassigned
        );
        let rename_unavailable = if !manager {
            Some(OWNER_ONLY.to_owned())
        } else if unassigned {
            Some(UNASSIGNED_TYPE.to_owned())
        } else {
            None
        };
        let delete_unavailable = if !manager {
            Some(OWNER_ONLY.to_owned())
        } else {
            activity.blocking_reason()
        };
        ManagedCollection {
            id: facts.collection.id,
            revision: facts.collection.revision,
            name: facts.collection.name,
            created_at: facts.collection.created_at,
            binding: facts.collection.binding,
            type_label,
            entry_count: facts.entry_count,
            removed_entry_count: facts.removed_entry_count,
            list_count: facts.list_count,
            member_count: manager.then_some(facts.member_count),
            your_role: role,
            can_manage: manager,
            can_rename: rename_unavailable.is_none(),
            can_delete: delete_unavailable.is_none(),
            blocking_work: manager.then_some(
                activity.open_imports + activity.folder_imports + activity.batches + activity.tasks,
            ),
            rename_unavailable,
            delete_unavailable,
        }
    }

    /// Reject a name that looks the same as another collection the actor
    /// can see. `except` is the collection being renamed or created.
    pub(crate) fn require_distinct_collection_name(
        &self,
        actor: &Principal,
        name: &str,
        except: CollectionId,
        administration: bool,
    ) -> Result<()> {
        let key = collection_name_key(name);
        let visible = if actor.administrator && administration {
            self.management.all_collections()?
        } else {
            self.reader.collections(actor.user_id)?
        };
        if let Some(other) = visible
            .iter()
            .find(|other| other.id != except && collection_name_key(&other.name) == key)
        {
            return Err(Error::Invalid(format!(
                "That looks the same as the collection “{}”. Choose another name.",
                other.name
            )));
        }
        Ok(())
    }

    /// Give a collection a new display name. Its id, folder, entries, lists
    /// and access stay the same.
    pub fn rename_collection(
        &self,
        actor: &Principal,
        id: CollectionId,
        command: RenameCollectionCommand,
        administration: bool,
        context: &CommandContext,
    ) -> Result<ManagedCollection> {
        let role = self.require_manager(actor, id, administration)?;
        let name = validate_collection_name(&command.name)?;
        let request = RenameCollectionCommand {
            expected_revision: command.expected_revision,
            name: name.clone(),
        };
        // The receipt keeps the renamed collection record, which is what the
        // store records for crash recovery; the counts are read afresh.
        let _renamed: Collection = self.execute_command(
            actor,
            context,
            "collection.rename",
            &(id, &request),
            |effects| {
                let current = self.reader.collection(id)?;
                if current.revision != request.expected_revision {
                    return Err(Error::Conflict);
                }
                if matches!(current.binding, CollectionBinding::LegacyUnassigned) {
                    return Err(Error::Invalid(UNASSIGNED_TYPE.into()));
                }
                if current.name == name {
                    return Ok(current);
                }
                self.require_distinct_collection_name(actor, &name, id, administration)?;
                let revision = CollectionNameRevision {
                    collection_id: id,
                    revision: Revision(current.revision.0 + 1),
                    name: name.clone(),
                    renamed_at: self.authentication.now(),
                };
                effects.rename_collection(current.revision, revision)
            },
        )?;
        let facts = self.management.collection_fact(id)?;
        let activity = self
            .management
            .collection_activity()?
            .remove(&id)
            .unwrap_or_default();
        Ok(self.managed(facts, role, true, &activity, &self.modules.descriptors()))
    }

    /// What deleting this collection would remove, and what unfinished work
    /// stands in the way.
    pub fn collection_deletion_preview(
        &self,
        actor: &Principal,
        id: CollectionId,
        administration: bool,
    ) -> Result<CollectionDeletionPreview> {
        let role = self.require_manager(actor, id, administration)?;
        let facts = self.management.collection_fact(id)?;
        let counts = self.management.collection_deletion_counts(id)?;
        let blockers = self
            .management
            .collection_work(id)?
            .into_iter()
            .map(|work| self.blocker(actor, id, role, work, administration))
            .collect::<Result<_>>()?;
        Ok(CollectionDeletionPreview {
            collection_id: id,
            // The form to type; the comparison normalises both sides.
            name: visible_collection_name(&facts.collection.name),
            entry_count: facts.entry_count,
            removed_entry_count: facts.removed_entry_count,
            list_count: facts.list_count,
            member_count: facts.member_count,
            import_count: counts.import_count,
            extra_format_count: counts.extra_format_count,
            attachment_count: counts.attachment_count,
            summary: deletion_summary(&facts, &counts),
            notice: None,
            blockers,
        })
    }

    fn blocker(
        &self,
        actor: &Principal,
        own: CollectionId,
        role: Option<Role>,
        work: CollectionWork,
        administration: bool,
    ) -> Result<CollectionBlocker> {
        let mut description = match work.kind {
            // `steps` here is how much of the import's own work is running.
            CollectionWorkKind::Import => match (work.detail.as_str(), work.steps > 0) {
                ("staging", true) => "An import is still receiving its files".to_owned(),
                ("staging", false) => "An import's files never finished arriving. Finish sending them, or cancel it if it was abandoned".to_owned(),
                ("analyzing", true) => "An import is being checked".to_owned(),
                ("analyzing", false) => "Files uploaded but not attached yet. Open the import in Review to finish it, or cancel it".to_owned(),
                ("awaiting_review", _) => "An import is waiting for a decision in Review".to_owned(),
                ("publishing", true) => "An import is being added to the library".to_owned(),
                ("publishing", false) => "An import stopped while being added; the server finishes it by itself".to_owned(),
                _ => "An import is not finished".to_owned(),
            },
            CollectionWorkKind::FolderImport => {
                "An import of several folders from Add hasn't finished".to_owned()
            }
            CollectionWorkKind::Batch => match work.detail.as_str() {
                "metadata" => "Looking up names and covers for several entries".to_owned(),
                "music_preparation" => "Making extra formats for several albums".to_owned(),
                "accuraterip" => "Checking several albums with AccurateRip".to_owned(),
                _ => "A task covering several entries hasn't finished".to_owned(),
            },
            CollectionWorkKind::Task => task_description(&work.detail).to_owned(),
        };
        if work.waiting {
            description.push_str(" (waiting to start)");
        }
        if work.steps > 0 && work.kind != CollectionWorkKind::Import {
            let (one, many) = match work.kind {
                CollectionWorkKind::Batch => ("entry", "entries"),
                CollectionWorkKind::FolderImport => ("folder", "folders"),
                _ => ("step", "steps"),
            };
            description.push_str(&match work.steps {
                1 => format!(" (1 {one} still to do)"),
                n => format!(" ({n} {many} still to do)"),
            });
        }
        let others = work
            .collections
            .iter()
            .filter(|collection| **collection != own)
            .collect::<BTreeSet<_>>()
            .len();
        if work.kind == CollectionWorkKind::Batch && others > 0 {
            description.push_str(&format!(
                ". It also covers {} other collection{}; cancelling it stops its work there too",
                others,
                if others == 1 { "" } else { "s" }
            ));
        }
        if work.uploaded {
            description.push_str(". Its files were uploaded, and the only copy is kept on the server until it is added; cancelling it and then deleting the collection removes them");
        }
        let cancel_unavailable = if work.stopping {
            Some("It is already stopping.".to_owned())
        } else if work.shared {
            Some("Another import or request is waiting for this same check, so it can't be stopped from here. It will finish on its own, or stop once that other work is cancelled.".to_owned())
        } else if work.kind == CollectionWorkKind::Import && work.detail == "publishing" {
            Some("It is too late to cancel; it will finish on its own.".to_owned())
        } else if work.kind == CollectionWorkKind::Batch
            && work.started_by != actor.user_id
            && !self.may_manage_all(actor, &work.collections, administration)?
        {
            Some("It also covers collections you don't manage, so only the person who started it can cancel it.".to_owned())
        } else {
            None
        };
        Ok(CollectionBlocker {
            kind: work.kind,
            id: work.id,
            description,
            // Folder and entry names are collection content.
            title: role.and(work.title),
            started_by: work.started_by_name,
            started_at: work.started_at,
            can_cancel: cancel_unavailable.is_none(),
            cancel_unavailable,
        })
    }

    fn may_manage_all(
        &self,
        actor: &Principal,
        collections: &[CollectionId],
        administration: bool,
    ) -> Result<bool> {
        for collection in collections.iter().collect::<BTreeSet<_>>() {
            if !may_manage(
                self.role_of(actor, *collection)?,
                actor.administrator,
                administration,
            ) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Cancel one piece of unfinished work in a collection the caller
    /// manages, whoever started it. Returns the refreshed preview.
    pub fn cancel_collection_work(
        &self,
        actor: &Principal,
        id: CollectionId,
        command: CancelCollectionWorkCommand,
        administration: bool,
        context: &CommandContext,
    ) -> Result<CollectionDeletionPreview> {
        let role = self.require_manager(actor, id, administration)?;
        let cancelled = self.execute_command(
            actor,
            context,
            "collection.work.cancel",
            &(id, &command),
            |_| -> Result<bool> {
                // Only work that belongs to this collection can be cancelled
                // here. Work no longer listed has finished or stopped. The
                // cancels below store their own empty answer, not this
                // command's, so they run outside its receipt; each is safe to
                // repeat.
                let Some(work) = self
                    .management
                    .collection_work(id)?
                    .into_iter()
                    .find(|work| work.kind == command.kind && work.id == command.id)
                else {
                    return Ok(false);
                };
                let blocker = self.blocker(actor, id, role, work.clone(), administration)?;
                if let Some(reason) = blocker.cancel_unavailable {
                    return Err(Error::Invalid(reason));
                }
                match work.kind {
                    CollectionWorkKind::Import => {
                        // These store their own answer (the import), not this
                        // command's, so they run outside its receipt; cancelling
                        // an import again is harmless.
                        let import: ImportId = work.id.parse().map_err(|_| Error::NotFound)?;
                        let record = self.provisional_imports.import_record(import)?;
                        if self
                            .provisional_imports
                            .guided_ingest_intent(import)?
                            .is_some()
                        {
                            let _guard = self.guided_transitions.lock().map_err(|_| {
                                Error::Storage("guided transition lock poisoned".into())
                            })?;
                            self.provisional_imports
                                .cancel_guided_import(import, record.view.revision)?;
                        } else {
                            self.provisional_imports.cancel_import(import)?;
                        }
                        Ok(true)
                    }
                    // The store scopes cancellation to the account that
                    // started the work; this policy has already allowed it.
                    // Each kind goes the way its own cancel button sends it.
                    CollectionWorkKind::Task if work.detail == "music_derivative_batch" => {
                        let job: JobId = work.id.parse().map_err(|_| Error::NotFound)?;
                        self.jobs.cancel_preparation_batch(job, work.started_by)?;
                        Ok(true)
                    }
                    // A step whose extra-formats batch stopped (failed, say)
                    // is still claimed by that batch; the store refuses to
                    // cancel it alone, so the batch is cancelled, which stops
                    // its steps, and then the step itself if it is left.
                    CollectionWorkKind::Task if work.via_batch.is_some() => {
                        let (batch, owner) = work.via_batch.expect("checked above");
                        self.jobs.cancel_preparation_batch(batch, owner)?;
                        let step: JobId = work.id.parse().map_err(|_| Error::NotFound)?;
                        if self
                            .management
                            .collection_work(id)?
                            .iter()
                            .any(|left| left.id == work.id)
                        {
                            self.jobs.request_job_cancellation(step, work.started_by)?;
                        }
                        Ok(true)
                    }
                    CollectionWorkKind::FolderImport
                    | CollectionWorkKind::Batch
                    | CollectionWorkKind::Task => {
                        let job: JobId = work.id.parse().map_err(|_| Error::NotFound)?;
                        self.jobs.request_job_cancellation(job, work.started_by)?;
                        Ok(true)
                    }
                }
            },
        );
        // A conflict usually means the work moved on meanwhile: say what
        // actually happened.
        let cancelled = match cancelled {
            Err(Error::Conflict)
                if !self
                    .management
                    .collection_work(id)?
                    .iter()
                    .any(|work| work.kind == command.kind && work.id == command.id) =>
            {
                false
            }
            Err(Error::Conflict) => {
                return Err(Error::Invalid(
                    "This work is changing state right now, so it couldn't be cancelled. Try again in a moment.".into(),
                ));
            }
            other => other?,
        };
        let mut preview = self.collection_deletion_preview(actor, id, administration)?;
        if !cancelled {
            preview.notice = Some("That work has already finished or stopped.".into());
        }
        Ok(preview)
    }

    /// Permanently delete a collection: every entry (including removed
    /// ones), its originals, extra formats, artwork, attachments, lists,
    /// check results, finished imports and their history, access grants,
    /// email-receipt suggestions and its email connection. This can't be
    /// undone. The caller must have signed in within the last few minutes.
    /// Repeating a request that already succeeded returns the same result.
    pub fn delete_collection(
        &self,
        authenticated: &AuthenticatedPrincipal,
        id: CollectionId,
        command: DeleteCollectionCommand,
        administration: bool,
    ) -> Result<CollectionDeletionResult> {
        let actor = &authenticated.principal;
        if let Some(purged) = self.management.purged_collection(id)? {
            // Only people who could have deleted it learn it was deleted.
            if !(purged.owners.contains(&actor.user_id) || (actor.administrator && administration))
            {
                return Err(Error::Forbidden);
            }
            return Ok(CollectionDeletionResult {
                collection_id: purged.collection_id,
                name: purged.name,
                deleted_entries: purged.deleted_entries,
                files_pending: purged.files_pending,
            });
        }
        // An early refusal for people with no standing; the store checks
        // the role again where it counts.
        self.require_manager(actor, id, administration)?;
        self.management.purge_collection(
            id,
            actor.user_id,
            &DeletionConfirmation {
                command: &command,
                authenticated,
                now: self.authentication.now(),
                administration,
            },
        )
    }

    /// Remove the folders of deleted collections. Background work; stops
    /// early when `stop` says so. Returns whether work remains.
    pub fn finish_collection_deletions(
        &self,
        stop: &dyn Fn() -> bool,
        ignore_retry_delay: bool,
    ) -> Result<bool> {
        self.management
            .finish_collection_purges(stop, ignore_retry_delay)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_blocking_sentence_agrees_with_how_much_is_unfinished() {
        let one = CollectionActivity {
            open_imports: 1,
            ..Default::default()
        };
        assert_eq!(
            one.blocking_reason().unwrap(),
            "This collection still has 1 import that is not finished. Finish or cancel it first."
        );
        let several = CollectionActivity {
            open_imports: 1,
            tasks: 2,
            ..Default::default()
        };
        assert!(
            several
                .blocking_reason()
                .unwrap()
                .ends_with("Finish or cancel them first.")
        );
        assert_eq!(CollectionActivity::default().blocking_reason(), None);
    }

    #[test]
    fn the_summary_says_imports_and_their_files_go_even_without_entries() {
        let facts = CollectionFacts {
            collection: Collection {
                id: CollectionId::new(),
                revision: Revision(1),
                name: "Shelf".into(),
                created_at: Utc::now(),
                binding: CollectionBinding::LegacyUnassigned,
            },
            entry_count: 0,
            removed_entry_count: 0,
            list_count: 0,
            member_count: 1,
        };
        let counts = CollectionDeletionCounts {
            import_count: 3,
            ..Default::default()
        };
        let summary = deletion_summary(&facts, &counts);
        assert!(summary.contains("0 entries"), "{summary}");
        assert!(
            summary.contains("3 imports with their stored files"),
            "{summary}"
        );
    }
}
