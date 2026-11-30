//! One account's access across every collection, for server administrators
//! (Settings → Server → Accounts).
//!
//! An administrator may see every collection a person has a role in, and
//! change or take away those roles, without holding a role there
//! themselves. That is the only extra power: seeing a collection's entries
//! still needs a role in it, and giving someone access to a collection they
//! have no role in still needs an Owner of that collection
//! ([`CollectionService::grant`]).
//!
//! A change to several collections is written in one transaction, through
//! the same grant write and the same rules as a collection's People
//! settings ([`crate::security::grant_update`]). If any one change is
//! refused (the person is a collection's only Owner, or someone changed
//! their role meanwhile), nothing is changed. A crash part way leaves
//! nothing changed either, because the transaction never committed.
use crate::*;
use std::collections::{BTreeMap, BTreeSet};

/// The most collections one change may name.
const MAX_CHANGES: usize = 1000;

/// One of a person's roles, as the store reads it.
#[derive(Clone, Debug)]
pub struct AccountGrant {
    pub collection_id: CollectionId,
    pub role: Role,
    pub revision: Revision,
    /// Other enabled accounts that are Owners of the same collection.
    pub other_enabled_owners: u64,
}

/// One collection a person can reach, with their role in it.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AccountCollectionRole {
    pub collection_id: CollectionId,
    pub name: String,
    /// The collection type's name, when the type is known to this server.
    pub type_label: Option<String>,
    pub role: Role,
    /// Send this back with a change, so a change someone made meanwhile is
    /// refused instead of overwritten.
    pub revision: Revision,
    /// No other enabled account is an Owner of this collection, so the
    /// person's role here can't be lowered or removed until it has one
    /// (the same rule as the collection's People settings).
    pub only_owner: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AccountAccess {
    pub account: AccountView,
    /// Sorted by collection name.
    pub collections: Vec<AccountCollectionRole>,
}

/// A new role in one collection the person already has access to, or
/// `role: null` to take that access away.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, utoipa::ToSchema)]
pub struct AccountAccessChange {
    pub collection_id: CollectionId,
    pub expected_revision: Revision,
    pub role: Option<Role>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ChangeAccountAccess {
    pub changes: Vec<AccountAccessChange>,
}

impl CollectionService {
    fn require_account_access_administrator(
        &self,
        actor: &Principal,
        administration: bool,
    ) -> Result<()> {
        if !administration {
            return Err(Error::Forbidden);
        }
        self.require_administrator(actor)
    }

    /// Every collection `user` has a role in. Server administrators only,
    /// and only where administration is reachable on this listener.
    pub fn account_access(
        &self,
        actor: &Principal,
        user: UserId,
        administration: bool,
    ) -> Result<AccountAccess> {
        self.require_account_access_administrator(actor, administration)?;
        let account = self.administration.account(user)?;
        let grants = self.access.account_grants(user)?;
        let collections: BTreeMap<CollectionId, Collection> = self
            .management
            .all_collections()?
            .into_iter()
            .map(|collection| (collection.id, collection))
            .collect();
        let descriptors = self.modules.descriptors();
        let mut rows: Vec<AccountCollectionRole> = grants
            .into_iter()
            .filter_map(|grant| {
                // A grant whose collection is gone is not access to anything.
                let collection = collections.get(&grant.collection_id)?;
                let type_label = match &collection.binding {
                    CollectionBinding::Assigned { module } => descriptors
                        .iter()
                        .find(|descriptor| &descriptor.id == module)
                        .map(|descriptor| descriptor.collection_type_label.clone()),
                    CollectionBinding::LegacyUnassigned => None,
                };
                Some(AccountCollectionRole {
                    collection_id: grant.collection_id,
                    name: collection.name.clone(),
                    type_label,
                    role: grant.role,
                    revision: grant.revision,
                    only_owner: grant.role == Role::Owner && grant.other_enabled_owners == 0,
                })
            })
            .collect();
        rows.sort_by(|left, right| {
            collection_name_key(&left.name)
                .cmp(&collection_name_key(&right.name))
                .then(left.collection_id.cmp(&right.collection_id))
        });
        Ok(AccountAccess {
            account,
            collections: rows,
        })
    }

    /// Change or take away `user`'s role in one or more collections they
    /// already have access to, all at once or not at all. Returns their
    /// access afterwards.
    pub fn change_account_access(
        &self,
        authenticated: &AuthenticatedPrincipal,
        user: UserId,
        command: ChangeAccountAccess,
        administration: bool,
        context: &CommandContext,
    ) -> Result<AccountAccess> {
        self.require_recent_authentication(authenticated)?;
        let actor = &authenticated.principal;
        self.require_account_access_administrator(actor, administration)?;
        if command.changes.is_empty() || command.changes.len() > MAX_CHANGES {
            return Err(Error::Invalid(format!(
                "name between 1 and {MAX_CHANGES} collections to change"
            )));
        }
        let mut seen = BTreeSet::new();
        for change in &command.changes {
            if !seen.insert(change.collection_id) {
                return Err(Error::Invalid(
                    "each collection may be named only once in a change".into(),
                ));
            }
            // Giving access to a collection the person has no role in stays
            // with that collection's Owners.
            if change.expected_revision == Revision(0) {
                return Err(Error::Invalid(
                    "this changes existing access only; give new access from the collection's People settings or Give access".into(),
                ));
            }
        }
        let request = (user, &command.changes);
        self.execute_command(
            actor,
            context,
            "account.access.update",
            &request,
            |effects| effects.set_account_grants(actor.user_id, user, &command.changes),
        )?;
        self.account_access(actor, user, administration)
    }
}
