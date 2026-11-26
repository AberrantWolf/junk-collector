//! Indexed, payload-free browse queries. Policy is described by the typed query
//! and application-owned sort fields; this adapter only projects and selects.
use super::*;
use collector_core::{BrowseFilter, BrowseSort};

pub(crate) const FILES_ATTACHED: &str = "EXISTS(SELECT 1 FROM captures c, json_each(c.record,'$.representations') r, json_each(r.value,'$.files') f WHERE c.item_id=i.id)";
// Known audio tracks play from their originals through live conversion, so a
// CD rip counts as playable without a saved FLAC or Opus copy.
pub(crate) const PLAYABLE: &str = "EXISTS(SELECT 1 FROM captures c, json_each(c.record,'$.representations') r, json_each(r.value,'$.files') f WHERE c.item_id=i.id AND ((json_extract(r.value,'$.role')='preservation_master' AND (lower(json_extract(f.value,'$.name')) GLOB '*.flac' OR lower(json_extract(f.value,'$.name')) GLOB '*.mp3' OR lower(json_extract(f.value,'$.name')) GLOB '*.wav' OR lower(json_extract(f.value,'$.name')) GLOB '*.opus' OR lower(json_extract(f.value,'$.name')) GLOB '*.ogg')) OR (json_extract(r.value,'$.source') IS NOT NULL AND json_extract(r.value,'$.profile.codec') IN ('flac','opus') AND EXISTS(SELECT 1 FROM conversion_recipes cr WHERE cr.id=json_extract(r.value,'$.id') AND cr.collection_id=i.collection_id AND json_array_length(cr.record,'$.tracks')=1))) OR EXISTS(SELECT 1 FROM music_search m WHERE m.item_id=i.id))";
pub(crate) const LISTENING: &str = "(json_extract(i.record,'$.domain.module')='org.junk.music' OR EXISTS(SELECT 1 FROM music_search m WHERE m.item_id=i.id) OR EXISTS(SELECT 1 FROM captures c, json_each(c.record,'$.representations') r WHERE c.item_id=i.id AND EXISTS(SELECT 1 FROM conversion_recipes recipe WHERE recipe.id=json_extract(r.value,'$.id'))))";

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    scope: String,
    #[serde(default)]
    revision: Option<String>,
    key: String,
    title: String,
    id: String,
}

pub(super) fn project(db: &Connection, item: &Item) -> Result<()> {
    let (artist, platform) = collector_app::browse_sort_fields(item);
    let missing_last = |value: String| {
        if value.trim().is_empty() {
            "\u{10ffff}".into()
        } else {
            value.to_lowercase()
        }
    };
    db.execute("INSERT INTO browse_items VALUES (?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET title_key=excluded.title_key,artist_key=excluded.artist_key,platform_key=excluded.platform_key", params![item.id.to_string(),item.collection_id.to_string(),item.title.to_lowercase(),missing_last(artist),missing_last(platform),recent_key(item.updated_at)]).map_err(storage)?;
    crate::library::project_basic(db, item)?;
    library_care::project_health(db, item)
}
fn recent_key(time: chrono::DateTime<chrono::Utc>) -> String {
    // Fixed width gives newest-first lexicographic ordering without offsets.
    format!(
        "{:020}",
        i128::from(i64::MAX) - i128::from(time.timestamp_millis())
    )
}
pub(super) fn set_added(
    db: &Connection,
    id: ItemId,
    time: chrono::DateTime<chrono::Utc>,
) -> Result<()> {
    db.execute(
        "UPDATE browse_items SET recent_key=? WHERE id=?",
        params![recent_key(time), id.to_string()],
    )
    .map_err(storage)?;
    Ok(())
}
/// Rebuild creation order from the earliest retained, digest-checked revision,
/// never filesystem mtime or the latest edit. Reads metadata only at reindex.
pub(super) fn first_record_time(
    path: &Path,
    collection: CollectionId,
) -> Result<chrono::DateTime<chrono::Utc>> {
    let mut revisions = directories(&path.join("revisions"))?;
    revisions.sort();
    let first = revisions
        .first()
        .ok_or_else(|| Error::Storage("item has no revisions".into()))?;
    if first.join("manifest.v3.toml").exists() {
        return Ok(migration_v3::read_item(first, collection)?.0.updated_at);
    }
    let suffix = if first.join("manifest.v2.toml").exists() {
        ".v2"
    } else {
        ""
    };
    let manifest: Manifest = toml::from_str(
        &fs::read_to_string(first.join(format!("manifest{suffix}.toml"))).map_err(storage)?,
    )
    .map_err(storage)?;
    let bytes = fs::read(first.join(format!("record{suffix}.json"))).map_err(storage)?;
    if Digest::sha256(&bytes).hex != manifest.record_sha256 || manifest.collection_id != collection
    {
        return Err(Error::Storage(
            "earliest item revision digest/collection mismatch".into(),
        ));
    }
    let record: RevisionRecord = serde_json::from_slice(&bytes).map_err(storage)?;
    if record.item.id != manifest.item_id || record.item.revision != manifest.revision {
        return Err(Error::Storage(
            "earliest item revision identity mismatch".into(),
        ));
    }
    Ok(record.item.updated_at)
}

pub(super) fn browse(db: &Connection, user: UserId, query: BrowseQuery) -> Result<Page<Item>> {
    let page = rows(db, user, query, None, None)?;
    let mut items = page
        .items
        .into_iter()
        .map(|row| {
            serde_json::from_str(
                &row.record
                    .ok_or_else(|| Error::Storage("browse record missing".into()))?,
            )
            .map_err(storage)
        })
        .collect::<Result<Vec<Item>>>()?;
    for item in &mut items {
        hydrate_captures(db, item)?;
    }
    Ok(Page {
        items,
        next_cursor: page.next_cursor,
    })
}

pub(crate) struct BrowseRow {
    pub id: ItemId,
    pub collection_id: CollectionId,
    pub role: Role,
    pub generation: String,
    pub record: Option<String>,
    pub basic: String,
    pub retrying: bool,
    pub cursor: String,
}

pub(crate) fn rows(
    db: &Connection,
    user: UserId,
    query: BrowseQuery,
    cache: Option<(&str, &str)>,
    ids: Option<&[ItemId]>,
) -> Result<Page<BrowseRow>> {
    let QueryParts {
        sql,
        values,
        limit,
        scope,
        revision,
    } = query_parts(db, user, query, cache, ids)?;
    let mut stmt = db.prepare(&sql).map_err(storage)?;
    let mut rows = stmt
        .query(rusqlite::params_from_iter(values))
        .map_err(storage)?;
    let mut items = Vec::new();
    let mut next = None;
    let mut has_more = false;
    while let Some(row) = rows.next().map_err(storage)? {
        if items.len() == limit {
            has_more = true;
            break;
        }
        let item = BrowseRow {
            id: row
                .get::<_, String>(4)
                .map_err(storage)?
                .parse()
                .map_err(storage)?,
            collection_id: row
                .get::<_, String>(5)
                .map_err(storage)?
                .parse()
                .map_err(storage)?,
            role: role_from_database(row.get(6).map_err(storage)?)?,
            generation: row.get(1).map_err(storage)?,
            record: row.get(0).map_err(storage)?,
            basic: row.get(7).map_err(storage)?,
            retrying: row.get(8).map_err(storage)?,
            cursor: hex::encode(
                serde_json::to_vec(&Cursor {
                    scope: scope.clone(),
                    revision: revision.clone(),
                    key: row.get(2).map_err(storage)?,
                    title: row.get(3).map_err(storage)?,
                    id: row.get(4).map_err(storage)?,
                })
                .map_err(storage)?,
            ),
        };
        next = Some(Cursor {
            scope: scope.clone(),
            revision: revision.clone(),
            key: row.get(2).map_err(storage)?,
            title: row.get(3).map_err(storage)?,
            id: item.id.to_string(),
        });
        items.push(item);
    }
    // The loop consumes the lookahead row only when the page is full.
    let next_cursor = if has_more {
        next.map(|v| serde_json::to_vec(&v).map(hex::encode).map_err(storage))
            .transpose()?
    } else {
        None
    };
    drop(rows);
    drop(stmt);
    Ok(Page { items, next_cursor })
}

struct QueryParts {
    sql: String,
    values: Vec<rusqlite::types::Value>,
    limit: usize,
    scope: String,
    revision: Option<String>,
}

fn query_parts(
    db: &Connection,
    user: UserId,
    query: BrowseQuery,
    cache: Option<(&str, &str)>,
    ids: Option<&[ItemId]>,
) -> Result<QueryParts> {
    let limit = query.limit.unwrap_or(50).clamp(1, 200) as usize;
    let search = query.search.as_deref().unwrap_or("").trim();
    let revision = cache
        .map(|_| crate::library::cursor_revision(db, query.filter))
        .transpose()?;
    let scope = Digest::sha256(
        &serde_json::to_vec(&(
            user,
            query.collection_id,
            search,
            query.sort,
            query.filter,
            query.listening_only,
            cache,
            // Keep the ordinary browse cursor scope compatible.
            Option::<String>::None,
        ))
        .map_err(storage)?,
    )
    .hex;
    let cursor = match query.cursor {
        Some(raw) if raw.len() <= 32768 => {
            let bytes =
                hex::decode(raw).map_err(|_| Error::Invalid("invalid browse cursor".into()))?;
            let value: Cursor = serde_json::from_slice(&bytes)
                .map_err(|_| Error::Invalid("invalid browse cursor".into()))?;
            if cache.is_some() && value.revision.is_none() {
                return Err(Error::Conflict);
            }
            if value.scope != scope || value.id.parse::<ItemId>().is_err() {
                return Err(Error::Invalid(
                    "browse cursor belongs to different results".into(),
                ));
            }
            if value.revision != revision {
                return Err(Error::Conflict);
            }
            Some(value)
        }
        Some(_) => return Err(Error::Invalid("browse cursor is too large".into())),
        None => None,
    };
    let key = match query.sort {
        BrowseSort::Title => "b.title_key",
        BrowseSort::RecentlyAdded => "b.recent_key",
        BrowseSort::Artist => "b.artist_key",
        BrowseSort::Platform => "b.platform_key",
    };
    // These filters select committed records, never inspect source payloads.
    // For curators "Needs my attention" is exactly what Review lists under
    // Needs you. Viewers never see curation reasons: for them it stays scoped
    // to their own failed work and imports, so it cannot reveal anyone's.
    let needs_you = format!(
        "(CASE WHEN g.role>=1 THEN {} ELSE (EXISTS(SELECT 1 FROM private.jobs j WHERE j.item_id=i.id AND j.user_id=?1 AND j.state='failed') OR EXISTS(SELECT 1 FROM private.imports p WHERE p.item_id=i.id AND p.user_id=?1 AND p.phase='awaiting_review')) END)",
        crate::library_care::needs_you_condition()
    );
    let filter = match query.filter {
        BrowseFilter::All => "1",
        BrowseFilter::Wishlist => {
            if cache.is_some() {
                "json_extract(basic.record,'$.wishlist')=1"
            } else {
                "json_extract(i.record,'$.wishlist')=1"
            }
        }
        BrowseFilter::FilesAttached => {
            if cache.is_some() {
                "basic.files_attached=1"
            } else {
                FILES_ATTACHED
            }
        }
        BrowseFilter::Playable => {
            if cache.is_some() {
                "basic.playable=1"
            } else {
                PLAYABLE
            }
        }
        BrowseFilter::NeedsAttention => needs_you.as_str(),
        // The application evaluates the shared album resolver over these candidates.
        BrowseFilter::AlbumPlaybackNeedsAttention => {
            if cache.is_some() {
                "json_extract(basic.record,'$.module')='org.junk.music'"
            } else {
                "json_extract(i.record,'$.domain.module')='org.junk.music'"
            }
        }
        BrowseFilter::Removed => "1",
    };
    let terms = search
        .split_whitespace()
        .map(|word| format!("\"{}\"*", word.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" AND ");
    let fts = if terms.is_empty() {
        ""
    } else {
        " AND i.id IN (SELECT id FROM search WHERE search MATCH ?7)"
    };
    let listening = if query.listening_only {
        if cache.is_some() {
            "basic.listening=1"
        } else {
            LISTENING
        }
    } else {
        "1"
    };
    let (selected, joins) = if cache.is_some() {
        (
            "cached.record,COALESCE(v.token,'')",
            " LEFT JOIN library_entry_versions v ON v.item_id=i.id LEFT JOIN library_entries cached ON cached.item_id=i.id AND cached.token=v.token AND cached.namespace=?9 AND cached.language=?10 AND cached.role=g.role LEFT JOIN library_entry_basics basic ON basic.item_id=i.id LEFT JOIN library_entry_attempts attempts ON attempts.item_id=i.id AND attempts.namespace=?9 AND attempts.language=?10 AND attempts.role=g.role LEFT JOIN metadata_language_display display ON display.item_id=i.id AND display.language=lower(substr(?10,1,instr(?10||'-','-')-1))",
        )
    } else {
        ("i.record,''", "")
    };
    let basics = if cache.is_some() {
        "json_set(basic.record,'$.title',COALESCE(display.title,i.title),'$.subtitle',COALESCE(display.subtitle,i.subtitle)),COALESCE(attempts.token=v.token,0)"
    } else {
        "'',0"
    };
    let ids_filter = if ids.is_some() {
        " AND i.id IN (SELECT value FROM json_each(?11))"
    } else {
        ""
    };
    let sql = format!(
        "SELECT {selected},{key},b.title_key,i.id,i.collection_id,g.role,{basics} FROM browse_items b JOIN items i ON i.id=b.id JOIN private.grants g ON g.collection_id=i.collection_id AND g.user_id=?1 JOIN private.users u ON u.id=g.user_id AND u.enabled=1{joins} WHERE i.deleted={} AND {} AND (?2 IS NULL OR i.collection_id=?2) AND ({filter}) AND ({listening}) AND (?8=0 OR ({key},b.title_key,i.id)>(?3,?4,?5)){fts}{ids_filter} ORDER BY {key},b.title_key,i.id LIMIT ?6",
        i64::from(query.filter == BrowseFilter::Removed),
        if query.filter == BrowseFilter::Removed {
            "g.role>=1"
        } else {
            "1"
        }
    );
    use rusqlite::types::Value;
    let mut values = vec![
        Value::from(user.to_string()),
        query
            .collection_id
            .map(|v| Value::from(v.to_string()))
            .unwrap_or(Value::Null),
        Value::from(cursor.as_ref().map(|v| v.key.clone()).unwrap_or_default()),
        Value::from(cursor.as_ref().map(|v| v.title.clone()).unwrap_or_default()),
        Value::from(cursor.as_ref().map(|v| v.id.clone()).unwrap_or_default()),
        Value::from((limit + 1) as i64),
        Value::from(terms),
        Value::from(i64::from(cursor.is_some())),
    ];
    if let Some((namespace, language)) = cache {
        values.extend([
            Value::from(namespace.to_owned()),
            Value::from(language.to_owned()),
        ]);
    }
    if let Some(ids) = ids {
        values.push(Value::from(serde_json::to_string(ids).map_err(storage)?));
    }
    Ok(QueryParts {
        sql,
        values,
        limit,
        scope,
        revision,
    })
}

pub(crate) fn count(
    db: &Connection,
    user: UserId,
    mut query: BrowseQuery,
    namespace: &str,
    language: &str,
) -> Result<u64> {
    query.cursor = None;
    let QueryParts { sql, values, .. } =
        query_parts(db, user, query, Some((namespace, language)), None)?;
    let from = sql
        .find(" FROM browse_items")
        .ok_or_else(|| Error::Storage("browse query missing source".into()))?;
    let end = sql
        .rfind(" ORDER BY ")
        .ok_or_else(|| Error::Storage("browse query missing ordering".into()))?;
    let sql = format!("SELECT COUNT(*){}", &sql[from..end]);
    let mut stmt = db.prepare(&sql).map_err(storage)?;
    // Numbered SQL parameters retain gaps even when a predicate does not use them.
    let count = stmt.parameter_count();
    stmt.query_row(
        rusqlite::params_from_iter(values.into_iter().take(count)),
        |row| row.get(0),
    )
    .map_err(storage)
}
