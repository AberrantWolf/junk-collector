use crate::*;

impl Store {
    pub(crate) fn grant_record(
        &self,
        collection: CollectionId,
        user: UserId,
    ) -> Result<Option<GrantView>> {
        let db = lock(&self.db)?;
        let value: Option<(i64, u64, String)> = db
            .query_row(
                "SELECT g.role,g.revision,u.username FROM private.grants g JOIN private.users u ON u.id=g.user_id WHERE g.collection_id=? AND g.user_id=?",
                params![collection.to_string(), user.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(storage)?;
        value
            .map(|(role, revision, username)| {
                let role = role_from_database(role)?;
                Ok(GrantView {
                    collection_id: collection,
                    user_id: user,
                    username,
                    role,
                    revision: Revision(revision),
                    only_owner: only_owner(&db, collection, user, role)?,
                })
            })
            .transpose()
    }

    pub(crate) fn grants_record(
        &self,
        collection: CollectionId,
        search: &str,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<Page<GrantView>> {
        let db = lock(&self.db)?;
        let mut statement = db.prepare(
            "SELECT g.user_id,u.username,g.role,g.revision,(SELECT COUNT(*) FROM private.grants o JOIN private.users ou ON ou.id=o.user_id WHERE o.collection_id=g.collection_id AND o.user_id<>g.user_id AND o.role=?5 AND ou.enabled=1) FROM private.grants g JOIN private.users u ON u.id=g.user_id WHERE g.collection_id=?1 AND u.username>?2 AND instr(lower(u.username),lower(?3))>0 ORDER BY u.username,g.user_id LIMIT ?4",
        ).map_err(storage)?;
        let rows = statement
            .query_map(
                rusqlite::params![
                    collection.to_string(),
                    cursor.unwrap_or(""),
                    search,
                    u32::from(limit) + 1,
                    Role::Owner as i64
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, u64>(3)?,
                        row.get::<_, u64>(4)?,
                    ))
                },
            )
            .map_err(storage)?;
        let mut items: Vec<GrantView> = rows
            .map(|row| {
                let (user, username, role, revision, other_owners) = row.map_err(storage)?;
                let role = role_from_database(role)?;
                Ok(GrantView {
                    collection_id: collection,
                    user_id: user.parse().map_err(storage)?,
                    username,
                    role,
                    revision: Revision(revision),
                    only_owner: role == Role::Owner && other_owners == 0,
                })
            })
            .collect::<Result<_>>()?;
        let next_cursor = if items.len() > usize::from(limit) {
            items.truncate(usize::from(limit));
            items.last().map(|grant| grant.username.clone())
        } else {
            None
        };
        Ok(Page { items, next_cursor })
    }

    /// A grant write that records no security audit entry. Only test setup
    /// uses it (through `Catalog::grant`); access changes people make go
    /// through [`AccessPort::set_grant`] or `set_account_grants`, which are
    /// audited.
    pub(crate) fn set_grant_record(
        &self,
        collection: CollectionId,
        user: UserId,
        expected: Revision,
        role: Option<Role>,
    ) -> Result<Option<GrantView>> {
        let _authority = lock(&self.job_publication_gate)?;
        let mut db = lock(&self.db)?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(storage)?;
        let result = self.set_grant_effect(&tx, collection, user, expected, role)?;
        tx.commit().map_err(storage)?;
        Ok(result)
    }

    /// [`Self::set_grant_effect`], plus a security audit entry saying who
    /// changed whose access in which collection, from what role to what role
    /// (none for a new grant or a removal). The entry is written in `tx`, so
    /// it is saved with the change or not at all; a refused change writes
    /// none.
    pub(crate) fn audited_grant_effect(
        &self,
        tx: &rusqlite::Transaction<'_>,
        audit: GrantAudit,
        collection: CollectionId,
        user: UserId,
        expected: Revision,
        role: Option<Role>,
    ) -> Result<Option<GrantView>> {
        let previous: Option<i64> = tx
            .query_row(
                "SELECT role FROM private.grants WHERE collection_id=? AND user_id=?",
                params![collection.to_string(), user.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?;
        let previous = previous.map(role_from_database).transpose()?;
        let result = self.set_grant_effect(tx, collection, user, expected, role)?;
        auth::insert_security_audit(
            tx,
            Some(user),
            audit.event,
            serde_json::json!({
                "by": audit.by.to_string(),
                "collection_id": collection.to_string(),
                "old_role": previous,
                "new_role": role,
            }),
            self.clock.now().timestamp(),
        )?;
        Ok(result)
    }

    pub(crate) fn set_grant_effect(
        &self,
        tx: &Connection,
        collection: CollectionId,
        user: UserId,
        expected: Revision,
        role: Option<Role>,
    ) -> Result<Option<GrantView>> {
        let enabled: Option<bool> = tx
            .query_row(
                "SELECT enabled FROM private.users WHERE id=?",
                [user.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?;
        let enabled = enabled.ok_or(Error::NotFound)?;
        let current: Option<(i64, u64)> = tx
            .query_row(
                "SELECT role,revision FROM private.grants WHERE collection_id=? AND user_id=?",
                params![collection.to_string(), user.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(storage)?;
        let current_revision = current.map_or(0, |(_, revision)| revision);
        let other_owners: u64 = tx.query_row(
            "SELECT COUNT(*) FROM private.grants g JOIN private.users u ON u.id=g.user_id WHERE g.collection_id=? AND g.user_id<>? AND g.role=? AND u.enabled=1",
            params![collection.to_string(), user.to_string(), Role::Owner as i64], |row| row.get(0)).map_err(storage)?;
        collector_app::security::grant_update(
            &collector_app::security::GrantAuthority {
                account_enabled: enabled,
                current_role: current
                    .map(|(role, _)| role_from_database(role))
                    .transpose()?,
                current_revision: Revision(current_revision),
                other_enabled_owners: other_owners,
            },
            expected,
            role,
        )?;
        let previous: u64 = tx
            .query_row(
                "SELECT revision FROM private.grant_revisions WHERE collection_id=? AND user_id=?",
                params![collection.to_string(), user.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?
            .unwrap_or(current_revision);
        let next = previous
            .max(current_revision)
            .checked_add(1)
            .ok_or_else(|| Error::Storage("grant revision overflow".into()))?;
        tx.execute("INSERT INTO private.grant_revisions VALUES(?,?,?) ON CONFLICT(collection_id,user_id) DO UPDATE SET revision=excluded.revision",
            params![collection.to_string(),user.to_string(),next]).map_err(storage)?;
        let result = match role {
            Some(role) => {
                let revision = Revision(next);
                tx.execute(
                    "INSERT INTO private.grants(collection_id,user_id,role,revision) VALUES(?,?,?,?) ON CONFLICT(collection_id,user_id) DO UPDATE SET role=excluded.role,revision=excluded.revision",
                    params![collection.to_string(), user.to_string(), role as i64, revision.0],
                )
                .map_err(storage)?;
                Some(GrantView {
                    collection_id: collection,
                    user_id: user,
                    username: tx
                        .query_row(
                            "SELECT username FROM private.users WHERE id=?",
                            [user.to_string()],
                            |row| row.get(0),
                        )
                        .map_err(storage)?,
                    role,
                    revision,
                    // Other people's grants are not changed by this write,
                    // so the count read before it still holds.
                    only_owner: role == Role::Owner && other_owners == 0,
                })
            }
            None => {
                tx.execute(
                    "DELETE FROM private.grants WHERE collection_id=? AND user_id=? AND revision=?",
                    params![collection.to_string(), user.to_string(), expected.0],
                )
                .map_err(storage)?;
                None
            }
        };
        self.record_command(tx, &result)?;
        Ok(result)
    }
}

/// Whether `user`, holding `role` in `collection`, is its only enabled
/// Owner: the same count the grant write uses to refuse stepping down.
pub(crate) fn only_owner(
    db: &Connection,
    collection: CollectionId,
    user: UserId,
    role: Role,
) -> Result<bool> {
    if role != Role::Owner {
        return Ok(false);
    }
    let others: u64 = db
        .query_row(
            "SELECT COUNT(*) FROM private.grants g JOIN private.users u ON u.id=g.user_id WHERE g.collection_id=? AND g.user_id<>? AND g.role=? AND u.enabled=1",
            params![collection.to_string(), user.to_string(), Role::Owner as i64],
            |row| row.get(0),
        )
        .map_err(storage)?;
    Ok(others == 0)
}

/// Who made a grant change, and the security audit event it is written as.
pub(crate) struct GrantAudit {
    pub(crate) by: UserId,
    pub(crate) event: &'static str,
}

pub(crate) fn role_from_database(value: i64) -> Result<Role> {
    match value {
        0 => Ok(Role::Viewer),
        1 => Ok(Role::Curator),
        2 => Ok(Role::Owner),
        _ => Err(Error::Storage("invalid collection grant role".into())),
    }
}
pub(crate) fn project(tx: &Connection, record: &RevisionRecord, path: &str) -> Result<()> {
    let item = &record.item;
    item.validate()?;
    tx.execute("INSERT INTO items(id,collection_id,revision,title,subtitle,record,path,deleted) VALUES (?,?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET revision=excluded.revision,title=excluded.title,subtitle=excluded.subtitle,record=excluded.record,path=excluded.path,deleted=excluded.deleted", params![item.id.to_string(),item.collection_id.to_string(),item.revision.0,item.title,item.subtitle,serde_json::to_string(item).map_err(storage)?,path,item.deleted]).map_err(storage)?;
    browse::project(tx, item)?;
    music_credits::project(tx, item, None, &[], None, None)?;
    music_search::project(tx, item, None, &[], None)?;
    let extra_search = collector_app::music_search_extra_text(item, None, &[]);
    tx.execute("DELETE FROM search WHERE id=?", [item.id.to_string()])
        .map_err(storage)?;
    tx.execute(
        "INSERT INTO search VALUES (?,?,?)",
        params![
            item.id.to_string(),
            item.title,
            format!(
                "{} {} {} {}",
                item.subtitle,
                collector_app::browse_sort_fields(item).0,
                collector_app::browse_sort_fields(item).1,
                extra_search
            )
        ],
    )
    .map_err(storage)?;
    let metadata: Option<String> = tx
        .query_row(
            "SELECT record FROM metadata_authorities WHERE id=?",
            [item.id.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?;
    if let Some(raw) = metadata {
        let metadata = serde_json::from_str(&raw).map_err(storage)?;
        processing::project_effective_metadata_search(tx, &metadata)?;
    }
    for evidence in &record.evidence {
        let evidence = archive_v3::EvidenceRecordV3::from_wave1(item.collection_id, evidence);
        let serialized = serde_json::to_string(&evidence).map_err(storage)?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT record FROM evidence WHERE id=?",
                [evidence.id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?;
        match existing {
            Some(existing) if existing == serialized => {}
            Some(_) => {
                return Err(Error::Storage(format!(
                    "Evidence identity {} conflicts with its projected body",
                    evidence.id
                )));
            }
            None => {
                tx.execute(
                    "INSERT INTO evidence(id,collection_id,item_id,record) VALUES (?,?,?,?)",
                    params![
                        evidence.id.to_string(),
                        item.collection_id.to_string(),
                        evidence.item_id.map(|id| id.to_string()),
                        serialized
                    ],
                )
                .map_err(storage)?;
            }
        }
    }
    tx.execute(
        "DELETE FROM components WHERE item_id=?",
        [item.id.to_string()],
    )
    .map_err(storage)?;
    for specimen in &item.specimens {
        for component in &specimen.components {
            tx.execute(
                "INSERT INTO components VALUES (?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET position=excluded.position,carrier_id=excluded.carrier_id,record=excluded.record",
                params![component.id.to_string(), item.collection_id.to_string(), item.id.to_string(), specimen.id.to_string(), component.position, component.carrier.as_ref().map(|carrier| carrier.id.to_string()), serde_json::to_string(component).map_err(storage)?],
            ).map_err(storage)?;
        }
    }
    Ok(())
}

pub(crate) fn asset_belongs_to_item(asset: &Asset, item: &Item) -> bool {
    match asset.subject {
        AssetSubject::Item { item_id } => item_id == item.id,
        AssetSubject::Specimen { specimen_id } => item
            .specimens
            .iter()
            .any(|specimen| specimen.id == specimen_id),
        AssetSubject::Component { component_id } => item.specimens.iter().any(|specimen| {
            specimen
                .components
                .iter()
                .any(|component| component.id == component_id)
        }),
        AssetSubject::Capture { capture_id } => {
            item.captures.iter().any(|capture| capture.id == capture_id)
        }
    }
}

pub(crate) fn capture_for_representation(
    db: &Connection,
    collection: CollectionId,
    id: RepresentationId,
) -> Result<Capture> {
    let raw: String = db
        .query_row(
            "SELECT c.record FROM capture_representations cr
             JOIN captures c ON c.id=cr.capture_id
             WHERE cr.representation_id=?1 AND cr.collection_id=?2",
            params![id.to_string(), collection.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?
        .ok_or(Error::NotFound)?;
    serde_json::from_str(&raw).map_err(storage)
}

pub(crate) fn assets_for_item(
    db: &Connection,
    item: &Item,
) -> Result<Vec<archive_v3::AssetRecordV3>> {
    let mut subjects = std::collections::BTreeSet::from([("item", item.id.0)]);
    for specimen in &item.specimens {
        subjects.insert(("specimen", specimen.id.0));
        for component in &specimen.components {
            subjects.insert(("component", component.id.0));
        }
    }
    subjects.extend(
        item.captures
            .iter()
            .map(|capture| ("capture", capture.id.0)),
    );
    let mut assets = std::collections::BTreeMap::new();
    let mut statement = db
        .prepare(
            "SELECT record FROM assets
             WHERE collection_id=?1 AND deleted=0
               AND json_extract(record,'$.asset.subject.kind')=?2
               AND COALESCE(
                 json_extract(record,'$.asset.subject.item_id'),
                 json_extract(record,'$.asset.subject.specimen_id'),
                 json_extract(record,'$.asset.subject.component_id'),
                 json_extract(record,'$.asset.subject.capture_id')
               )=?3",
        )
        .map_err(storage)?;
    for (kind, id) in subjects {
        let rows = statement
            .query_map(
                params![item.collection_id.to_string(), kind, id.to_string()],
                |row| row.get::<_, String>(0),
            )
            .map_err(storage)?;
        for row in rows {
            let record: archive_v3::AssetRecordV3 =
                serde_json::from_str(&row.map_err(storage)?).map_err(storage)?;
            assets.insert(record.asset.id, record);
        }
    }
    for id in item.assets.iter().map(|asset| asset.id) {
        if let Some(raw) = db
            .query_row(
                "SELECT record FROM assets WHERE id=?",
                [id.to_string()],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(storage)?
        {
            let record: archive_v3::AssetRecordV3 = serde_json::from_str(&raw).map_err(storage)?;
            assets.insert(record.asset.id, record);
        }
    }
    Ok(assets.into_values().collect())
}

fn item_nested_ids(item: &Item) -> Vec<(&'static str, uuid::Uuid)> {
    let mut ids = Vec::new();
    for specimen in &item.specimens {
        ids.push(("specimen", specimen.id.0));
        for loan in &specimen.loans {
            ids.push(("loan", loan.id.0));
        }
        for component in &specimen.components {
            ids.push(("component", component.id.0));
            if let Some(carrier) = &component.carrier {
                ids.push(("carrier", carrier.id.0));
            }
        }
    }
    ids
}

fn item_contains_nested(item: &Item, kind: &str, id: uuid::Uuid) -> bool {
    match kind {
        "specimen" => item.specimens.iter().any(|s| s.id.0 == id),
        "loan" => item
            .specimens
            .iter()
            .any(|s| s.loans.iter().any(|l| l.id.0 == id)),
        "component" => item
            .specimens
            .iter()
            .any(|s| s.components.iter().any(|c| c.id.0 == id)),
        "carrier" => item.specimens.iter().any(|s| {
            s.components
                .iter()
                .any(|c| c.carrier.as_ref().is_some_and(|car| car.id.0 == id))
        }),
        _ => false,
    }
}

pub(crate) fn find_item_owning_nested(
    db: &Connection,
    collection: Option<CollectionId>,
    kind: &str,
    id: uuid::Uuid,
) -> Result<Option<Item>> {
    let id_str = id.to_string();
    // Fast indexed path via components table for component/carrier/specimen.
    let fast_item_id: Option<String> = match kind {
        "component" => db
            .query_row(
                "SELECT item_id FROM components WHERE id=?1 AND (?2 IS NULL OR collection_id=?2)",
                params![&id_str, collection.map(|c| c.to_string())],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?,
        "carrier" => db
            .query_row(
                "SELECT item_id FROM components WHERE carrier_id=?1 AND (?2 IS NULL OR collection_id=?2) LIMIT 1",
                params![&id_str, collection.map(|c| c.to_string())],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?,
        "specimen" => db
            .query_row(
                "SELECT item_id FROM components WHERE specimen_id=?1 AND (?2 IS NULL OR collection_id=?2) LIMIT 1",
                params![&id_str, collection.map(|c| c.to_string())],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?,
        _ => None,
    };
    if let Some(item_id) = fast_item_id
        && let Some(raw) = db
            .query_row("SELECT record FROM items WHERE id=?1", [&item_id], |row| {
                row.get::<_, String>(0)
            })
            .optional()
            .map_err(storage)?
    {
        let mut item: Item = serde_json::from_str(&raw).map_err(storage)?;
        if item_contains_nested(&item, kind, id) {
            item.captures.clear();
            item.assets.clear();
            return Ok(Some(item));
        }
    }
    if matches!(kind, "component" | "carrier") {
        // Every persisted component and carrier is projected into `components`.
        return Ok(None);
    }
    let rows: Vec<String> = if let Some(collection) = collection {
        let mut stmt = db
            .prepare("SELECT record FROM items WHERE collection_id=?1 AND instr(record,?2)>0")
            .map_err(storage)?;
        let iter = stmt
            .query_map(params![collection.to_string(), &id_str], |row| row.get(0))
            .map_err(storage)?;
        iter.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(storage)?
    } else {
        let mut stmt = db
            .prepare("SELECT record FROM items WHERE instr(record,?1)>0")
            .map_err(storage)?;
        let iter = stmt
            .query_map([&id_str], |row| row.get(0))
            .map_err(storage)?;
        iter.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(storage)?
    };
    for raw in rows {
        let mut item: Item = serde_json::from_str(&raw).map_err(storage)?;
        if item_contains_nested(&item, kind, id) {
            item.captures.clear();
            item.assets.clear();
            return Ok(Some(item));
        }
    }
    Ok(None)
}

fn add_item_to_graph(
    db: &Connection,
    graph: &mut CollectionGraph,
    id: ItemId,
    collection: CollectionId,
) -> Result<bool> {
    if graph.items.iter().any(|v| v.id == id) {
        return Ok(false);
    }
    let raw: Option<String> = db
        .query_row(
            "SELECT record FROM items WHERE id=?1 AND collection_id=?2",
            params![id.to_string(), collection.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?;
    let Some(raw) = raw else {
        return Ok(false);
    };
    let mut item: Item = serde_json::from_str(&raw).map_err(storage)?;
    item.captures.clear();
    item.assets.clear();
    graph.items.push(item);
    Ok(true)
}

fn add_capture_to_graph(
    db: &Connection,
    graph: &mut CollectionGraph,
    id: CaptureId,
    collection: CollectionId,
) -> Result<bool> {
    if graph.captures.iter().any(|v| v.id == id) {
        return Ok(false);
    }
    let raw: Option<String> = db
        .query_row(
            "SELECT record FROM captures WHERE id=?1 AND collection_id=?2",
            params![id.to_string(), collection.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?;
    let Some(raw) = raw else {
        return Ok(false);
    };
    graph
        .captures
        .push(serde_json::from_str(&raw).map_err(storage)?);
    Ok(true)
}

pub(crate) fn validate_change(
    db: &Connection,
    graph: CollectionGraph,
    collection: CollectionId,
) -> Result<()> {
    validate_group_change(db, graph, collection, &std::collections::BTreeSet::new())
}

pub(crate) fn validate_group_change(
    db: &Connection,
    mut graph: CollectionGraph,
    collection: CollectionId,
    transferred_roots: &std::collections::BTreeSet<String>,
) -> Result<()> {
    let owner: Collection = projected_record(db, "collections", &collection.to_string())?;
    if matches!(owner.binding, CollectionBinding::LegacyUnassigned) {
        return Err(Error::Invalid(
            "legacy unassigned collections are content-read-only".into(),
        ));
    }
    let collection_str = collection.to_string();
    // 1. Check root and nested UUID ownership across collections and items.
    for item in &graph.items {
        let existing_col: Option<String> = db
            .query_row(
                "SELECT collection_id FROM items WHERE id=?1",
                [item.id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?;
        if let Some(existing_col) = existing_col
            && existing_col != collection_str
        {
            return Err(Error::Invalid(
                "entity identity is reused across collections".into(),
            ));
        }
        let item_id_str = item.id.to_string();
        for (kind, nested_id) in item_nested_ids(item) {
            if let Some(existing_owner) = find_item_owning_nested(db, None, kind, nested_id)? {
                if existing_owner.collection_id != collection {
                    return Err(Error::Invalid(
                        "entity identity is reused across collections".into(),
                    ));
                }
                let existing_owner_id = existing_owner.id.to_string();
                if existing_owner.id != item.id
                    && !(transferred_roots.contains(&existing_owner_id)
                        && transferred_roots.contains(&item_id_str))
                {
                    return Err(Error::Invalid(
                        "entity identity is reused by another owner".into(),
                    ));
                }
            }
        }
    }
    let mut rep_lookup = db
        .prepare("SELECT capture_id,collection_id FROM capture_representations WHERE representation_id=?1")
        .map_err(storage)?;
    for capture in &graph.captures {
        let existing_col: Option<String> = db
            .query_row(
                "SELECT collection_id FROM captures WHERE id=?1",
                [capture.id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?;
        if let Some(existing_col) = existing_col
            && existing_col != collection_str
        {
            return Err(Error::Invalid(
                "entity identity is reused across collections".into(),
            ));
        }
        let capture_id_str = capture.id.to_string();
        for rep in &capture.representations {
            let existing: Option<(String, String)> = rep_lookup
                .query_row([rep.id.to_string()], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()
                .map_err(storage)?;
            if let Some((existing_cap_id, existing_col)) = existing {
                if existing_col != collection_str {
                    return Err(Error::Invalid(
                        "entity identity is reused across collections".into(),
                    ));
                }
                if existing_cap_id != capture_id_str {
                    return Err(Error::Invalid(
                        "entity identity is reused by another owner".into(),
                    ));
                }
            }
        }
    }
    drop(rep_lookup);
    for asset in &graph.assets {
        let existing_col: Option<String> = db
            .query_row(
                "SELECT collection_id FROM assets WHERE id=?1",
                [asset.id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?;
        if let Some(existing_col) = existing_col
            && existing_col != collection_str
        {
            return Err(Error::Invalid(
                "entity identity is reused across collections".into(),
            ));
        }
    }
    // 2. Load inbound captures and assets for each item in graph (both its
    //    existing persisted state and its new state) so removing or moving a
    //    nested physical part cannot leave an unattached Capture/Asset dangling.
    let initial_item_ids: Vec<ItemId> = graph.items.iter().map(|i| i.id).collect();
    let mut cap_by_item = db
        .prepare("SELECT record FROM captures WHERE collection_id=?1 AND item_id=?2")
        .map_err(storage)?;
    let mut cap_by_specimen = db
        .prepare("SELECT record FROM captures WHERE collection_id=?1 AND json_extract(record,'$.association.specimen_id')=?2")
        .map_err(storage)?;
    let mut cap_by_component = db
        .prepare("SELECT record FROM captures WHERE collection_id=?1 AND json_extract(record,'$.association.component_id')=?2")
        .map_err(storage)?;
    let mut cap_by_carrier = db
        .prepare("SELECT record FROM captures WHERE collection_id=?1 AND json_extract(record,'$.association.carrier_id')=?2")
        .map_err(storage)?;
    for item_id in initial_item_ids {
        let mut check_items = Vec::new();
        if let Some(raw) = db
            .query_row(
                "SELECT record FROM items WHERE id=?1 AND collection_id=?2",
                params![item_id.to_string(), &collection_str],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(storage)?
        {
            let mut existing: Item = serde_json::from_str(&raw).map_err(storage)?;
            existing.captures.clear();
            for raw in cap_by_item
                .query_map(params![&collection_str, item_id.to_string()], |row| {
                    row.get::<_, String>(0)
                })
                .map_err(storage)?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(storage)?
            {
                let cap: Capture = serde_json::from_str(&raw).map_err(storage)?;
                if !graph.captures.iter().any(|c| c.id == cap.id) {
                    graph.captures.push(cap.clone());
                }
                existing.captures.push(cap);
            }
            check_items.push(existing);
        } else {
            for raw in cap_by_item
                .query_map(params![&collection_str, item_id.to_string()], |row| {
                    row.get::<_, String>(0)
                })
                .map_err(storage)?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(storage)?
            {
                let cap: Capture = serde_json::from_str(&raw).map_err(storage)?;
                if !graph.captures.iter().any(|c| c.id == cap.id) {
                    graph.captures.push(cap);
                }
            }
        }
        if let Some(current) = graph.items.iter().find(|i| i.id == item_id).cloned() {
            check_items.push(current);
        }
        for check_item in &check_items {
            for (kind, nested_id) in item_nested_ids(check_item) {
                let stmt = match kind {
                    "specimen" => &mut cap_by_specimen,
                    "component" => &mut cap_by_component,
                    "carrier" => &mut cap_by_carrier,
                    _ => continue,
                };
                for raw in stmt
                    .query_map(params![&collection_str, nested_id.to_string()], |row| {
                        row.get::<_, String>(0)
                    })
                    .map_err(storage)?
                    .collect::<std::result::Result<Vec<_>, _>>()
                    .map_err(storage)?
                {
                    let cap: Capture = serde_json::from_str(&raw).map_err(storage)?;
                    if !graph.captures.iter().any(|c| c.id == cap.id) {
                        graph.captures.push(cap);
                    }
                }
            }
            for record in assets_for_item(db, check_item)? {
                if !record.deleted && !graph.assets.iter().any(|a| a.id == record.asset.id) {
                    graph.assets.push(record.asset);
                }
            }
        }
    }
    drop(cap_by_item);
    drop(cap_by_specimen);
    drop(cap_by_component);
    drop(cap_by_carrier);
    // 3. Load outbound targets referenced by captures and assets in graph.
    loop {
        let mut added = false;
        let captures_snapshot = graph.captures.clone();
        for cap in &captures_snapshot {
            if let Some(item_id) = cap.association.item_id {
                added |= add_item_to_graph(db, &mut graph, item_id, collection)?;
            }
            for (kind, id) in [
                ("specimen", cap.association.specimen_id.map(|v| v.0)),
                ("component", cap.association.component_id.map(|v| v.0)),
                ("carrier", cap.association.carrier_id.map(|v| v.0)),
            ] {
                if let Some(id) = id {
                    let already = graph
                        .items
                        .iter()
                        .any(|i| item_contains_nested(i, kind, id));
                    if !already
                        && let Some(owner_item) =
                            find_item_owning_nested(db, Some(collection), kind, id)?
                        && !graph.items.iter().any(|i| i.id == owner_item.id)
                    {
                        graph.items.push(owner_item);
                        added = true;
                    }
                }
            }
        }
        let assets_snapshot = graph.assets.clone();
        for asset in &assets_snapshot {
            match asset.subject {
                AssetSubject::Item { item_id } => {
                    added |= add_item_to_graph(db, &mut graph, item_id, collection)?;
                }
                AssetSubject::Capture { capture_id } => {
                    added |= add_capture_to_graph(db, &mut graph, capture_id, collection)?;
                }
                AssetSubject::Specimen { specimen_id } => {
                    if !graph
                        .items
                        .iter()
                        .any(|i| item_contains_nested(i, "specimen", specimen_id.0))
                        && let Some(owner_item) = find_item_owning_nested(
                            db,
                            Some(collection),
                            "specimen",
                            specimen_id.0,
                        )?
                        && !graph.items.iter().any(|i| i.id == owner_item.id)
                    {
                        graph.items.push(owner_item);
                        added = true;
                    }
                }
                AssetSubject::Component { component_id } => {
                    if !graph
                        .items
                        .iter()
                        .any(|i| item_contains_nested(i, "component", component_id.0))
                        && let Some(owner_item) = find_item_owning_nested(
                            db,
                            Some(collection),
                            "component",
                            component_id.0,
                        )?
                        && !graph.items.iter().any(|i| i.id == owner_item.id)
                    {
                        graph.items.push(owner_item);
                        added = true;
                    }
                }
            }
        }
        if !added {
            break;
        }
    }
    graph.validate_for_collection(&owner)
}

pub(crate) fn asset_legacy_payloads(
    archive: &Path,
    state: &Path,
    item_path: &Path,
    asset: &Asset,
) -> Result<Vec<archive_v3::LegacyPayloadV3>> {
    let mut values = Vec::new();
    for (role, file) in std::iter::once(("original", &asset.file))
        .chain(asset.thumbnail.as_ref().map(|file| ("thumbnail", file)))
    {
        let collection_path = item_path
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| Error::Storage("item path has no collection parent".into()))?;
        let current = collection_path
            .join("assets")
            .join(asset.id.to_string())
            .join("payload")
            .join(&file.name);
        let legacy = item_path
            .join("assets")
            .join(asset.id.to_string())
            .join(&file.name);
        let staged = state
            .join("asset-publication")
            .join(asset.id.to_string())
            .join(&file.name);
        let source = if current.is_file() {
            &current
        } else if staged.is_file() {
            &staged
        } else {
            &legacy
        };
        if !source.is_file() {
            return Err(Error::Storage(format!(
                "Asset payload is missing: {}",
                source.display()
            )));
        }
        let published = if source == &legacy { &legacy } else { &current };
        values.push(archive_v3::LegacyPayloadV3 {
            role: role.into(),
            relative_path: relative(archive, published)?,
            sha256: Digest::sha256(&fs::read(source).map_err(storage)?).hex,
        });
    }
    Ok(values)
}

pub(crate) fn staged_asset_payloads(
    archive: &Path,
    state: &Path,
    collection_path: &Path,
    asset: &Asset,
) -> Result<Vec<V3PayloadPublication>> {
    let staging = state.join("asset-publication").join(asset.id.to_string());
    if !staging.try_exists().map_err(storage)? {
        return Ok(vec![]);
    }
    let mut payloads = Vec::new();
    for file in std::iter::once(&asset.file).chain(asset.thumbnail.iter()) {
        let source = staging.join(&file.name);
        if !source.is_file()
            || Digest::sha256(&fs::read(&source).map_err(storage)?).hex != file.digest.hex
        {
            return Err(Error::Storage(
                "staged Asset payload does not match its record".into(),
            ));
        }
        let published = collection_path
            .join("assets")
            .join(asset.id.to_string())
            .join("payload")
            .join(&file.name);
        payloads.push(V3PayloadPublication {
            source,
            published_path: relative(archive, &published)?,
            sha256: file.digest.hex.clone(),
        });
    }
    Ok(payloads)
}

pub(crate) fn project_capture(tx: &Connection, capture: &Capture) -> Result<()> {
    let previous_item: Option<String> = tx
        .query_row(
            "SELECT item_id FROM captures WHERE id=?1",
            [capture.id.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?
        .flatten();

    let capture_id_str = capture.id.to_string();
    let collection_id_str = capture.collection_id.to_string();
    let item_id_str = capture.association.item_id.map(|id| id.to_string());
    tx.execute(
        "INSERT INTO captures VALUES (?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET collection_id=excluded.collection_id,revision=excluded.revision,item_id=excluded.item_id,record=excluded.record",
        params![&capture_id_str, &collection_id_str, capture.revision.0, &item_id_str, serde_json::to_string(capture).map_err(storage)?],
    ).map_err(storage)?;
    tx.execute(
        "DELETE FROM capture_representations WHERE capture_id=?1",
        [&capture_id_str],
    )
    .map_err(storage)?;
    for rep in &capture.representations {
        tx.execute(
            "INSERT INTO capture_representations(representation_id,collection_id,capture_id,item_id) VALUES(?1,?2,?3,?4)
             ON CONFLICT(representation_id) DO UPDATE SET collection_id=excluded.collection_id,capture_id=excluded.capture_id,item_id=excluded.item_id",
            params![rep.id.to_string(), &collection_id_str, &capture_id_str, &item_id_str],
        )
        .map_err(storage)?;
    }
    if let Some(previous) = previous_item
        .map(|id| id.parse::<ItemId>())
        .transpose()
        .map_err(storage)?
        .filter(|id| Some(*id) != capture.association.item_id)
    {
        music_search::refresh(tx, previous)?;
    }
    if let Some(item) = capture.association.item_id {
        music_search::refresh(tx, item)?;
    }
    Ok(())
}

pub(crate) fn project_evidence_record(
    tx: &Connection,
    evidence: &archive_v3::EvidenceRecordV3,
) -> Result<()> {
    evidence.validate()?;
    let serialized = serde_json::to_string(evidence).map_err(storage)?;
    let existing: Option<String> = tx
        .query_row(
            "SELECT record FROM evidence WHERE id=?",
            [evidence.id.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?;
    match existing {
        Some(value) if value == serialized => Ok(()),
        Some(_) => Err(Error::Storage(
            "Evidence identity conflicts with its immutable body".into(),
        )),
        None => {
            tx.execute(
                "INSERT INTO evidence(id,collection_id,item_id,record) VALUES(?,?,?,?)",
                params![
                    evidence.id.to_string(),
                    evidence.collection_id.to_string(),
                    evidence.item_id.map(|id| id.to_string()),
                    serialized
                ],
            )
            .map_err(storage)?;
            Ok(())
        }
    }
}

impl Store {
    /// The Evidence record already published under `id`, if any. When an
    /// earlier publication stopped after moving its revision folder into the
    /// archive but before writing the catalog row, the folder is read back,
    /// its bytes checked against its manifest, and its catalog row written
    /// now. Publishing it again would make new bytes (a new transaction id)
    /// and be refused as a conflict, so callers reuse what this returns.
    /// The caller holds the archive writer.
    pub(crate) fn committed_evidence_under_writer(
        &self,
        collection: &Path,
        collection_id: CollectionId,
        id: EvidenceId,
    ) -> Result<Option<archive_v3::EvidenceRecordV3>> {
        let projected: Option<String> = lock(&self.db)?
            .query_row(
                "SELECT record FROM evidence WHERE id=?",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?;
        if let Some(record) = projected {
            return serde_json::from_str(&record).map(Some).map_err(storage);
        }
        let Some(record) = migration_v3::read_published_evidence(collection, collection_id, id)?
        else {
            return Ok(None);
        };
        let revisions = collection
            .join("evidence")
            .join(id.to_string())
            .join("revisions");
        let mut published = Vec::new();
        for revision in directories(&revisions)? {
            for file in ["record.v3.json", "manifest.v3.toml"] {
                published.push(relative(&self.archive, &revision.join(file))?);
            }
        }
        let checkpoint = index_checkpoint::PublishedCheckpoint::observe(&self.archive, &published)?;
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        project_evidence_record(&tx, &record)?;
        checkpoint.apply(&tx)?;
        tx.commit().map_err(storage)?;
        tracing::info!(evidence = %id, "adopted Evidence published before an interruption");
        Ok(Some(record))
    }
}

pub(crate) fn hydrate_captures(db: &Connection, item: &mut Item) -> Result<()> {
    let mut statement = db
        .prepare("SELECT record FROM captures WHERE item_id=? AND collection_id=? ORDER BY id")
        .map_err(storage)?;
    let rows = statement
        .query_map(
            [item.id.to_string(), item.collection_id.to_string()],
            |row| row.get::<_, String>(0),
        )
        .map_err(storage)?;
    item.captures = rows
        .map(|row| serde_json::from_str(&row.map_err(storage)?).map_err(storage))
        .collect::<Result<Vec<_>>>()?;
    item.captures.retain(|capture| {
        !item.lifecycle.historical_captures.contains(&capture.id)
            && !item
                .lifecycle
                .reimport
                .as_ref()
                .is_some_and(|pending| !pending.completed && pending.capture_id == capture.id)
    });
    let mut assets = item
        .assets
        .drain(..)
        .map(|asset| (asset.id, asset))
        .collect::<std::collections::BTreeMap<_, _>>();
    for record in assets_for_item(db, item)? {
        if asset_belongs_to_item(&record.asset, item) {
            if record.deleted {
                assets.remove(&record.asset.id);
            } else {
                assets.insert(record.asset.id, record.asset);
            }
        }
    }
    item.assets = assets.into_values().collect();
    Ok(())
}

pub(crate) fn projected_records<T: serde::de::DeserializeOwned>(
    db: &Connection,
    sql: &str,
    collection: CollectionId,
) -> Result<Vec<T>> {
    let mut statement = db.prepare(sql).map_err(storage)?;
    let rows = statement
        .query_map([collection.to_string()], |row| row.get::<_, String>(0))
        .map_err(storage)?;
    rows.map(|row| serde_json::from_str(&row.map_err(storage)?).map_err(storage))
        .collect()
}

pub(crate) fn graph_from_projection(
    db: &Connection,
    collection: CollectionId,
) -> Result<CollectionGraph> {
    let mut items: Vec<Item> = projected_records(
        db,
        "SELECT record FROM items WHERE collection_id=?",
        collection,
    )?;
    for item in &mut items {
        hydrate_captures(db, item)?;
    }
    let asset_records: Vec<archive_v3::AssetRecordV3> = projected_records(
        db,
        "SELECT record FROM assets WHERE collection_id=?",
        collection,
    )?;
    Ok(CollectionGraph {
        captures: projected_records(
            db,
            "SELECT record FROM captures WHERE collection_id=?",
            collection,
        )?,
        assets: asset_records
            .into_iter()
            .filter(|record| !record.deleted)
            .map(|record| record.asset)
            .collect(),
        items,
    })
}

pub(crate) fn projected_record<T: serde::de::DeserializeOwned>(
    db: &Connection,
    table: &str,
    id: &str,
) -> Result<T> {
    let sql = format!("SELECT record FROM {table} WHERE id=?");
    let record: String = db
        .query_row(&sql, [id], |row| row.get(0))
        .optional()
        .map_err(storage)?
        .ok_or(Error::NotFound)?;
    serde_json::from_str(&record).map_err(storage)
}

pub(crate) fn projected_revision(
    db: &Connection,
    table: &str,
    id: &str,
    collection: CollectionId,
) -> Result<u64> {
    let sql = format!("SELECT revision,collection_id FROM {table} WHERE id=?");
    let current: Option<(u64, String)> = db
        .query_row(&sql, [id], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()
        .map_err(storage)?;
    match current {
        Some((_, owner)) if owner != collection.to_string() => Err(Error::Invalid(
            "entity identity cannot move across collections".into(),
        )),
        Some((revision, _)) => Ok(revision),
        None => Ok(0),
    }
}

pub(crate) fn collection_path(
    db: &Connection,
    archive: &Path,
    collection: CollectionId,
) -> Result<PathBuf> {
    let path: String = db
        .query_row(
            "SELECT path FROM collections WHERE id=?",
            [collection.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?
        .ok_or(Error::NotFound)?;
    Ok(archive.join(path))
}

pub(crate) fn publish_typed_revision<T: Serialize>(
    archive: &Path,
    collection: &Path,
    directory_kind: &str,
    entity_id: String,
    collection_id: CollectionId,
    revision: Revision,
    value: &T,
) -> Result<()> {
    #[derive(Serialize)]
    struct TypedManifest {
        schema_version: u32,
        entity_type: String,
        entity_id: String,
        collection_id: CollectionId,
        revision: Revision,
        record_sha256: String,
    }
    let bytes = serde_json::to_vec_pretty(value).map_err(storage)?;
    let manifest = TypedManifest {
        schema_version: 2,
        entity_type: directory_kind.trim_end_matches('s').into(),
        entity_id: entity_id.clone(),
        collection_id,
        revision,
        record_sha256: Digest::sha256(&bytes).hex,
    };
    let stage = archive
        .join(".staging")
        .join(TransactionId::new().to_string());
    fs::create_dir(&stage).map_err(storage)?;
    write_new(&stage.join("record.json"), &bytes)?;
    let manifest_bytes = toml::to_string_pretty(&manifest)
        .map_err(storage)?
        .into_bytes();
    write_new(&stage.join("manifest.toml"), &manifest_bytes)?;
    sync_directory(&stage)?;
    let revisions = collection
        .join(directory_kind)
        .join(entity_id)
        .join("revisions");
    fs::create_dir_all(&revisions).map_err(storage)?;
    let destination = revisions.join(format!("{:020}", revision.0));
    if destination.try_exists().map_err(storage)? {
        if fs::read(destination.join("record.json")).map_err(storage)? != bytes
            || fs::read(destination.join("manifest.toml")).map_err(storage)? != manifest_bytes
        {
            return Err(Error::Storage(
                "typed entity revision conflicts with immutable archive data".into(),
            ));
        }
        fs::remove_dir_all(&stage).map_err(storage)?;
    } else {
        fs::rename(&stage, &destination).map_err(storage)?;
    }
    sync_directory(&revisions)?;
    // Persist newly created entity/type directories as well as the revision entry.
    let mut parent = revisions.parent();
    while let Some(path) = parent {
        sync_directory(path)?;
        if path == archive {
            break;
        }
        parent = path.parent();
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
pub(crate) struct V3TypedManifest {
    pub(crate) schema_version: u32,
    pub(crate) entity_type: String,
    pub(crate) entity_id: String,
    pub(crate) collection_id: CollectionId,
    pub(crate) revision: Revision,
    pub(crate) record_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) transaction_id: Option<TransactionId>,
}

pub(crate) struct V3RevisionTarget<'a> {
    pub(crate) collection: &'a Path,
    pub(crate) directory_kind: &'a str,
    pub(crate) entity_id: String,
    pub(crate) collection_id: CollectionId,
    pub(crate) expected: Revision,
    pub(crate) revision: Revision,
}

pub(crate) struct V3PayloadPublication {
    pub(crate) source: PathBuf,
    pub(crate) published_path: String,
    pub(crate) sha256: String,
}

pub(crate) fn publish_v3_revision<T: Serialize>(
    store: &Store,
    target: V3RevisionTarget<'_>,
    value: T,
    evidence: Vec<archive_v3::EvidenceReferenceV3>,
) -> Result<TransactionId> {
    publish_v3_revision_with_payloads(store, target, value, evidence, vec![])
}

pub(crate) fn publish_v3_revision_with_payloads<T: Serialize>(
    store: &Store,
    target: V3RevisionTarget<'_>,
    value: T,
    evidence: Vec<archive_v3::EvidenceReferenceV3>,
    payloads: Vec<V3PayloadPublication>,
) -> Result<TransactionId> {
    publish_v3_revision_controlled(
        store,
        target,
        value,
        evidence,
        payloads,
        TransactionId::new(),
        None,
        &mut || Ok(()),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn publish_v3_revision_controlled<T: Serialize>(
    store: &Store,
    target: V3RevisionTarget<'_>,
    value: T,
    evidence: Vec<archive_v3::EvidenceReferenceV3>,
    payloads: Vec<V3PayloadPublication>,
    transaction_id: TransactionId,
    derivative_job: Option<JobId>,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<TransactionId> {
    let V3RevisionTarget {
        collection,
        directory_kind,
        entity_id,
        collection_id,
        expected,
        revision,
    } = target;
    checkpoint()?;
    let envelope = archive_v3::RevisionEnvelopeV3::new(transaction_id, value, evidence);
    let record_bytes = serde_json::to_vec_pretty(&envelope).map_err(storage)?;
    let manifest = V3TypedManifest {
        schema_version: 3,
        entity_type: directory_kind.trim_end_matches('s').into(),
        entity_id: entity_id.clone(),
        collection_id,
        revision,
        record_sha256: Digest::sha256(&record_bytes).hex,
        transaction_id: Some(transaction_id),
    };
    let manifest_bytes = toml::to_string_pretty(&manifest)
        .map_err(storage)?
        .into_bytes();
    let stage_relative = format!(".staging/{transaction_id}");
    let destination_relative = format!(
        "{}/{directory_kind}/{entity_id}/revisions/{:020}",
        relative(&store.archive, collection)?,
        revision.0
    );
    let mut artifacts = payloads
        .iter()
        .enumerate()
        .map(|(index, payload)| publication::JournalArtifact {
            kind: publication::ArtifactKind::Payload,
            staged_path: format!("{stage_relative}/payloads/{index}"),
            published_path: payload.published_path.clone(),
            sha256: payload.sha256.clone(),
        })
        .collect::<Vec<_>>();
    artifacts.extend([
        publication::JournalArtifact {
            kind: publication::ArtifactKind::Revision,
            staged_path: format!("{stage_relative}/record.v3.json"),
            published_path: format!("{destination_relative}/record.v3.json"),
            sha256: Digest::sha256(&record_bytes).hex,
        },
        publication::JournalArtifact {
            kind: publication::ArtifactKind::Revision,
            staged_path: format!("{stage_relative}/manifest.v3.toml"),
            published_path: format!("{destination_relative}/manifest.v3.toml"),
            sha256: Digest::sha256(&manifest_bytes).hex,
        },
    ]);
    let journal = publication::PublicationJournal::new(
        transaction_id,
        directory_kind.trim_end_matches('s'),
        entity_id,
        Some(collection_id),
        expected,
        revision,
        artifacts,
    )?;
    if let Some(result) = &store.command_result {
        store.prepare_command(
            "archive",
            &format!("{destination_relative}/record.v3.json"),
            &Digest::sha256(&record_bytes).hex,
            result,
        )?;
    }
    let journals = publication::PublicationJournalStore::new(&store.archive);
    journals.write_new(&journal)?;
    store
        .publication_fault
        .check(PublicationFaultPoint::Prepared)?;

    let stage = store.archive.join(&stage_relative);
    fs::create_dir(&stage).map_err(storage)?;
    if !payloads.is_empty() {
        let payload_stage = stage.join("payloads");
        fs::create_dir(&payload_stage).map_err(storage)?;
        for (index, payload) in payloads.iter().enumerate() {
            let target = payload_stage.join(index.to_string());
            copy_publication_file(&payload.source, &target, u64::MAX, checkpoint)?;
            if files::hash_file_checked(&target, u64::MAX, checkpoint)?
                .1
                .hex
                != payload.sha256
            {
                return Err(Error::Storage(
                    "staged Asset payload digest mismatch".into(),
                ));
            }
        }
        sync_directory(&payload_stage)?;
    }
    write_new(&stage.join("record.v3.json"), &record_bytes)?;
    write_new(&stage.join("manifest.v3.toml"), &manifest_bytes)?;
    sync_directory(&stage)?;
    journals.advance(transaction_id, publication::PublicationPhase::BytesStaged)?;
    store
        .publication_fault
        .check(PublicationFaultPoint::BytesStaged)?;
    checkpoint()?;
    for (index, payload) in payloads.iter().enumerate() {
        checkpoint()?;
        let staged = stage.join("payloads").join(index.to_string());
        let published = store.archive.join(&payload.published_path);
        let parent = published
            .parent()
            .ok_or_else(|| Error::Storage("Asset payload has no parent".into()))?;
        fs::create_dir_all(parent).map_err(storage)?;
        if published.try_exists().map_err(storage)? {
            if files::hash_file_checked(&published, u64::MAX, checkpoint)?
                .1
                .hex
                != payload.sha256
            {
                return Err(Error::Storage(
                    "published Asset payload conflicts with retry".into(),
                ));
            }
            // Another revision already uses this file; record that before the
            // staged copy goes, so undoing this save never removes it.
            journals.reuse_payload(transaction_id, &payload.published_path)?;
            fs::remove_file(&staged).map_err(storage)?;
        } else {
            fs::rename(&staged, &published).map_err(storage)?;
        }
        sync_directory(parent)?;
    }
    let payload_stage = stage.join("payloads");
    if payload_stage.try_exists().map_err(storage)? {
        fs::remove_dir(&payload_stage).map_err(storage)?;
        sync_directory(&stage)?;
    }
    journals.advance(
        transaction_id,
        publication::PublicationPhase::PayloadPublished,
    )?;
    store
        .publication_fault
        .check(PublicationFaultPoint::PayloadPublished)?;

    let _publication_gate = if derivative_job.is_some() {
        Some(lock(&store.job_publication_gate)?)
    } else {
        None
    };
    checkpoint()?;
    let destination = store.archive.join(&destination_relative);
    let revisions = destination
        .parent()
        .ok_or_else(|| Error::Storage("revision destination has no parent".into()))?;
    fs::create_dir_all(revisions).map_err(storage)?;
    if destination.try_exists().map_err(storage)? {
        if fs::read(destination.join("record.v3.json")).map_err(storage)? != record_bytes
            || fs::read(destination.join("manifest.v3.toml")).map_err(storage)? != manifest_bytes
        {
            return Err(Error::Storage(
                "schema-3 entity revision conflicts with immutable archive data".into(),
            ));
        }
        fs::remove_dir_all(&stage).map_err(storage)?;
    } else {
        fs::rename(&stage, &destination).map_err(storage)?;
    }
    sync_directory(revisions)?;
    let mut parent = revisions.parent();
    while let Some(path) = parent {
        sync_directory(path)?;
        if path == store.archive {
            break;
        }
        parent = path.parent();
    }
    journals.advance(
        transaction_id,
        publication::PublicationPhase::RevisionCommitted,
    )?;
    if let Some(job) = derivative_job {
        lock(&store.db)?.execute("UPDATE private.jobs SET phase='revision_committed',cancellation_requested=0 WHERE id=? AND kind='music_derivative'", [job.to_string()]).map_err(storage)?;
    }
    drop(_publication_gate);
    store
        .publication_fault
        .check(PublicationFaultPoint::RevisionCommitted)?;
    Ok(transaction_id)
}

pub(crate) fn finish_v3_publication(store: &Store, transaction_id: TransactionId) -> Result<()> {
    let journals = publication::PublicationJournalStore::new(&store.archive);
    journals.advance(
        transaction_id,
        publication::PublicationPhase::ProjectionApplied,
    )?;
    store
        .publication_fault
        .check(PublicationFaultPoint::ProjectionApplied)?;
    journals.advance(transaction_id, publication::PublicationPhase::Completed)?;
    store
        .publication_fault
        .check(PublicationFaultPoint::Completed)?;
    let journal = journals.read_transaction(transaction_id)?;
    let checkpoint = index_checkpoint::PublishedCheckpoint::observe(
        &store.archive,
        &journal
            .artifacts
            .iter()
            .map(|artifact| artifact.published_path.clone())
            .collect::<Vec<_>>(),
    )?;
    {
        let mut db = lock(&store.db)?;
        let tx = db.transaction().map_err(storage)?;
        checkpoint.apply(&tx)?;
        tx.commit().map_err(storage)?;
    }
    journals.finish(transaction_id)
}

pub(crate) trait TypedArchiveEntity {
    const KIND: &'static str;
    fn archive_id(&self) -> String;
    fn archive_collection(&self) -> CollectionId;
    fn archive_revision(&self) -> Revision;
}
impl TypedArchiveEntity for CollectionBindingRevision {
    const KIND: &'static str = "collection_metadata";
    fn archive_id(&self) -> String {
        self.collection_id.to_string()
    }
    fn archive_collection(&self) -> CollectionId {
        self.collection_id
    }
    fn archive_revision(&self) -> Revision {
        self.revision
    }
}
impl TypedArchiveEntity for Capture {
    const KIND: &'static str = "capture";
    fn archive_id(&self) -> String {
        self.id.to_string()
    }
    fn archive_collection(&self) -> CollectionId {
        self.collection_id
    }
    fn archive_revision(&self) -> Revision {
        self.revision
    }
}

pub(crate) fn read_latest_records<T: serde::de::DeserializeOwned + TypedArchiveEntity>(
    root: &Path,
    collection: CollectionId,
) -> Result<Vec<T>> {
    if !root.try_exists().map_err(storage)? {
        return Ok(Vec::new());
    }
    let mut result = Vec::new();
    for entity in directories(root)? {
        let revisions = entity.join("revisions");
        if !revisions.try_exists().map_err(storage)? {
            continue;
        }
        let mut versions = directories(&revisions)?;
        versions.sort();
        if let Some(version) = versions.last() {
            if version
                .join("manifest.v3.toml")
                .try_exists()
                .map_err(storage)?
            {
                let manifest: V3TypedManifest = toml::from_str(
                    &fs::read_to_string(version.join("manifest.v3.toml")).map_err(storage)?,
                )
                .map_err(storage)?;
                let bytes = fs::read(version.join("record.v3.json")).map_err(storage)?;
                if Digest::sha256(&bytes).hex != manifest.record_sha256 {
                    return Err(Error::Storage(
                        "typed schema-3 entity digest mismatch".into(),
                    ));
                }
                let envelope: archive_v3::RevisionEnvelopeV3<T> =
                    serde_json::from_slice(&bytes).map_err(storage)?;
                let record = envelope.record;
                if manifest.schema_version != 3
                    || envelope.schema_version != 3
                    || manifest
                        .transaction_id
                        .is_some_and(|value| value != envelope.transaction_id)
                    || manifest.entity_type != T::KIND
                    || manifest.entity_id != record.archive_id()
                    || manifest.collection_id != record.archive_collection()
                    || manifest.collection_id != collection
                    || manifest.revision != record.archive_revision()
                {
                    return Err(Error::Storage(
                        "typed schema-3 entity manifest identity mismatch".into(),
                    ));
                }
                result.push(record);
                continue;
            }
            let bytes = fs::read(version.join("record.json")).map_err(storage)?;
            #[derive(Deserialize)]
            struct TypedManifest {
                schema_version: u32,
                entity_type: String,
                entity_id: String,
                collection_id: CollectionId,
                revision: Revision,
                record_sha256: String,
            }
            let manifest: TypedManifest = toml::from_str(
                &fs::read_to_string(version.join("manifest.toml")).map_err(storage)?,
            )
            .map_err(storage)?;
            if Digest::sha256(&bytes).hex != manifest.record_sha256 {
                return Err(Error::Storage("typed entity digest mismatch".into()));
            }
            let record: T = serde_json::from_slice(&bytes).map_err(storage)?;
            if manifest.schema_version != 2
                || manifest.entity_type != T::KIND
                || manifest.entity_id != record.archive_id()
                || manifest.collection_id != record.archive_collection()
                || manifest.collection_id != collection
                || manifest.revision != record.archive_revision()
            {
                return Err(Error::Storage(
                    "typed entity manifest identity mismatch".into(),
                ));
            }
            result.push(record);
        }
    }
    Ok(result)
}
pub(crate) fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(storage)?;
    f.write_all(bytes).map_err(storage)?;
    f.sync_all().map_err(storage)
}
pub(crate) fn sync_directory(path: &Path) -> Result<()> {
    File::open(path).and_then(|f| f.sync_all()).map_err(storage)
}

/// A filesystem step's error, naming what was being done and to which path,
/// so the log and the message say what to fix.
pub(crate) fn fs_error(operation: &str, path: &Path, error: std::io::Error) -> Error {
    // EXDEV: the two paths are on different filesystems.
    if error.raw_os_error() == Some(18) {
        return Error::Storage(format!(
            "can't {operation} {}: it is on a different filesystem from the rest of the archive. The archive must be one filesystem; a separate disk or mount inside it isn't supported",
            path.display()
        ));
    }
    Error::Storage(format!("can't {operation} {}: {error}", path.display()))
}

/// Rename within the archive, with an error that names both paths.
pub(crate) fn move_path(from: &Path, to: &Path) -> Result<()> {
    fs::rename(from, to)
        .map_err(|error| fs_error(&format!("move to {} the folder", to.display()), from, error))?;
    if let Some(parent) = from.parent() {
        sync_directory(parent)?;
    }
    Ok(())
}
pub(crate) fn ensure_restore_complete(root: &Path) -> Result<()> {
    match fs::symlink_metadata(root.join(".restore-in-progress")) {
        Ok(_) => Err(Error::Unavailable("incomplete restore: retain these roots for inspection and restore into newly empty roots".into())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(storage(error)),
    }
}
pub(crate) fn private_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(storage)?;
    }
    Ok(())
}
pub(crate) fn relative(root: &Path, path: &Path) -> Result<String> {
    path.strip_prefix(root)
        .map_err(storage)?
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::Invalid("non-UTF8 archive path".into()))
}
/// The newest revision folder under `revisions`, when its number is above
/// `projected` (the revision the catalog holds). Only folder names are read.
pub(crate) fn newer_revision(revisions: &Path, projected: u64) -> Result<Option<PathBuf>> {
    if !revisions.try_exists().map_err(storage)? {
        return Ok(None);
    }
    let mut found = directories(revisions)?;
    found.sort();
    Ok(found.pop().filter(|latest| {
        latest
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.parse::<u64>().ok())
            .is_some_and(|number| number > projected)
    }))
}

pub(crate) fn directories(path: &Path) -> Result<Vec<PathBuf>> {
    fs::read_dir(path)
        .map_err(storage)?
        .filter_map(|entry| match entry {
            Ok(e) => match e.file_type() {
                Ok(t) if t.is_dir() && item_purge::hidden(&e.path()) => None,
                Ok(t) if t.is_dir() => match group_publication::visible_revision(&e.path()) {
                    Ok(true) => Some(Ok(e.path())),
                    Ok(false) => None,
                    Err(error) => Some(Err(error)),
                },
                Ok(_) => None,
                Err(e) => Some(Err(storage(e))),
            },
            Err(e) => Some(Err(storage(e))),
        })
        .collect()
}
pub(crate) fn slug(value: &str) -> String {
    let text: String = value
        .chars()
        .take(60)
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    if text.trim_matches('-').is_empty() {
        "item".into()
    } else {
        text
    }
}

pub(crate) fn copy_publication_file(
    source: &Path,
    target: &Path,
    mut remaining: u64,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<()> {
    use std::io::Read;
    let mut source = File::open(source).map_err(storage)?;
    let mut target = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(target)
        .map_err(storage)?;
    let mut buffer = vec![0; 1024 * 1024];
    loop {
        checkpoint()?;
        let count = source.read(&mut buffer).map_err(storage)?;
        if count == 0 {
            break;
        }
        remaining = remaining
            .checked_sub(count as u64)
            .ok_or_else(|| Error::Invalid("staged file exceeds its declared length".into()))?;
        target.write_all(&buffer[..count]).map_err(storage)?;
    }
    target.sync_all().map_err(storage)
}
