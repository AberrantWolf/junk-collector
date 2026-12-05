//! Rebuildable music credit index. Role grouping and person keys are computed
//! in `collector-app`; this adapter only stores and queries projected rows.
use super::*;
use collector_app::{
    MusicCreditEntriesQuery, MusicCreditMatchRow, MusicCreditPeopleQuery, MusicCreditPerson,
};

pub(super) fn install(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS music_credits(
            collection_id TEXT NOT NULL,
            item_id TEXT NOT NULL,
            disc INTEGER NOT NULL,
            track INTEGER NOT NULL,
            role TEXT NOT NULL,
            role_label TEXT NOT NULL,
            person_key TEXT NOT NULL,
            display_name TEXT NOT NULL,
            display_name_key TEXT NOT NULL,
            detail TEXT NOT NULL,
            PRIMARY KEY(item_id, disc, track, role, person_key)
        );
        CREATE INDEX IF NOT EXISTS music_credits_browse
            ON music_credits(collection_id, role, display_name_key, person_key);
        CREATE INDEX IF NOT EXISTS music_credits_person
            ON music_credits(collection_id, person_key, role, item_id, disc, track);",
    )
    .map_err(storage)
}

pub(super) fn project(
    db: &Connection,
    item: &Item,
    display: Option<&ResolvedMetadataDisplay>,
    candidates: &[MetadataCandidateObservation],
    artist: Option<&str>,
    domain_overrides: Option<&collector_core::ModuleData>,
) -> Result<()> {
    db.execute(
        "DELETE FROM music_credits WHERE item_id=?",
        [item.id.to_string()],
    )
    .map_err(storage)?;
    let rows = collector_app::music_credits_projection_with_discogs(
        item,
        display,
        candidates,
        artist,
        domain_overrides,
    );
    if rows.is_empty() {
        return Ok(());
    }
    let mut stmt = db
        .prepare(
            "INSERT OR IGNORE INTO music_credits(
                collection_id, item_id, disc, track, role, role_label,
                person_key, display_name, display_name_key, detail
            ) VALUES(?,?,?,?,?,?,?,?,?,?)",
        )
        .map_err(storage)?;
    for row in rows {
        stmt.execute(params![
            row.collection_id.to_string(),
            row.item_id.to_string(),
            row.disc,
            row.track,
            row.role,
            row.role_label,
            row.person_key,
            row.display_name,
            row.display_name_key,
            row.detail,
        ])
        .map_err(storage)?;
    }
    Ok(())
}

pub(super) fn people(
    db: &Connection,
    collection: CollectionId,
    user: UserId,
    query: MusicCreditPeopleQuery,
) -> Result<Page<MusicCreditPerson>> {
    let limit = query.limit.unwrap_or(50);
    if !(1..=200).contains(&limit) {
        return Err(Error::Invalid("invalid music credits page size".into()));
    }
    let offset = query.offset.unwrap_or(0);
    if offset > 100_000 {
        return Err(Error::Invalid("music credits offset exceeds bound".into()));
    }
    let role = query
        .role
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "all")
        .map(str::to_ascii_lowercase);
    let search = collector_app::normalized_music_search(query.search.as_deref().unwrap_or(""));
    let mut stmt = db
        .prepare(
            "WITH visible AS (
                SELECT
                    c.item_id,
                    c.track,
                    c.role,
                    c.role_label,
                    c.person_key,
                    c.display_name,
                    c.display_name_key,
                    (c.person_key LIKE 'discogs%' OR c.person_key LIKE 'name:%' OR c.person_key LIKE 'label:%' OR c.person_key LIKE 'artist:%') AS is_non_mb
                FROM music_credits c
                JOIN items i ON i.id = c.item_id
                JOIN private.grants g ON g.collection_id = c.collection_id AND g.user_id = ?1
                WHERE c.collection_id = ?2
                  AND i.deleted = 0
                  AND (?3 IS NULL OR c.role = ?3)
                  AND (?4 = '' OR instr(c.display_name_key, ?4) > 0)
            ),
            unique_mb AS (
                SELECT display_name_key, role, MIN(person_key) AS mb_key
                FROM visible
                WHERE is_non_mb = 0
                GROUP BY display_name_key, role
                HAVING COUNT(DISTINCT person_key) = 1
            ),
            grouped AS (
                SELECT
                    v.item_id,
                    v.track,
                    v.role,
                    v.role_label,
                    CASE
                        WHEN v.is_non_mb = 0 THEN v.person_key
                        WHEN u.mb_key IS NOT NULL THEN u.mb_key
                        ELSE v.person_key
                    END AS effective_key,
                    v.display_name,
                    v.display_name_key
                FROM visible v
                LEFT JOIN unique_mb u
                  ON u.display_name_key = v.display_name_key AND u.role = v.role
            )
            SELECT
                effective_key,
                MIN(display_name) AS display_name,
                role,
                MIN(role_label) AS role_label,
                COUNT(DISTINCT item_id) AS album_count,
                COUNT(CASE WHEN track > 0 THEN 1 END) AS track_count
            FROM grouped
            GROUP BY effective_key, role
            ORDER BY MIN(display_name_key), effective_key, role
            LIMIT ?5 OFFSET ?6",
        )
        .map_err(storage)?;
    let rows = stmt
        .query_map(
            params![
                user.to_string(),
                collection.to_string(),
                role,
                search,
                u32::from(limit) + 1,
                offset,
            ],
            |row| {
                Ok(MusicCreditPerson {
                    person_key: row.get(0)?,
                    display_name: row.get(1)?,
                    role: row.get(2)?,
                    role_label: row.get(3)?,
                    album_count: row.get(4)?,
                    track_count: row.get(5)?,
                })
            },
        )
        .map_err(storage)?;
    let mut items = rows
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    let next_cursor = if items.len() > usize::from(limit) {
        items.pop();
        Some((offset + u32::from(limit)).to_string())
    } else {
        None
    };
    Ok(Page { items, next_cursor })
}

pub(super) fn entries(
    db: &Connection,
    collection: CollectionId,
    user: UserId,
    query: &MusicCreditEntriesQuery,
) -> Result<Page<MusicCreditMatchRow>> {
    let limit = query.limit.unwrap_or(50);
    if !(1..=100).contains(&limit) {
        return Err(Error::Invalid(
            "invalid music credit entries page size".into(),
        ));
    }
    let offset = query.offset.unwrap_or(0);
    if offset > 100_000 {
        return Err(Error::Invalid(
            "music credit entries offset exceeds bound".into(),
        ));
    }
    let role = query
        .role
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "all")
        .map(str::to_ascii_lowercase);
    let trimmed_key = query.person_key.trim();
    let key_is_non_mb = trimmed_key.starts_with("discogs")
        || trimmed_key.starts_with("name:")
        || trimmed_key.starts_with("label:")
        || trimmed_key.starts_with("artist:");
    let soft_name_key: Option<String> = if query.include_same_name {
        db.query_row(
            "SELECT display_name_key FROM music_credits WHERE collection_id = ?1 AND person_key = ?2 LIMIT 1",
            params![collection.to_string(), trimmed_key],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?
    } else {
        None
    };
    // Soft-link across sources only (never merge two distinct MusicBrainz MBIDs).
    let soft_match_sql = if key_is_non_mb {
        "(c.person_key = ?3 OR (?7 IS NOT NULL AND c.display_name_key = ?7))"
    } else {
        "(c.person_key = ?3 OR (?7 IS NOT NULL AND c.display_name_key = ?7 AND (c.person_key LIKE 'discogs%' OR c.person_key LIKE 'name:%' OR c.person_key LIKE 'label:%' OR c.person_key LIKE 'artist:%')))"
    };
    let row_soft_match_sql = if key_is_non_mb {
        "(c.person_key = ?3 OR (?5 IS NOT NULL AND c.display_name_key = ?5))"
    } else {
        "(c.person_key = ?3 OR (?5 IS NOT NULL AND c.display_name_key = ?5 AND (c.person_key LIKE 'discogs%' OR c.person_key LIKE 'name:%' OR c.person_key LIKE 'label:%' OR c.person_key LIKE 'artist:%')))"
    };
    // Page by distinct album (item_id) ordered by title_key so large credit lists
    // are never truncated silently and every returned album has all its rows.
    let mut id_stmt = db
        .prepare(&format!(
            "SELECT c.item_id
            FROM music_credits c
            JOIN items i ON i.id = c.item_id
            LEFT JOIN browse_items b ON b.id = c.item_id
            JOIN private.grants g ON g.collection_id = c.collection_id AND g.user_id = ?1
            WHERE c.collection_id = ?2
              AND i.deleted = 0
              AND {soft_match_sql}
              AND (?4 IS NULL OR c.role = ?4)
            GROUP BY c.item_id
            ORDER BY COALESCE(b.title_key, lower(i.title)), c.item_id
            LIMIT ?5 OFFSET ?6"
        ))
        .map_err(storage)?;
    let mut item_ids: Vec<String> = id_stmt
        .query_map(
            params![
                user.to_string(),
                collection.to_string(),
                trimmed_key,
                role,
                u32::from(limit) + 1,
                offset,
                soft_name_key,
            ],
            |row| row.get(0),
        )
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    let next_cursor = if item_ids.len() > usize::from(limit) {
        item_ids.pop();
        Some((offset + u32::from(limit)).to_string())
    } else {
        None
    };
    let mut out = Vec::new();
    let mut row_stmt = db
        .prepare(&format!(
            "SELECT c.item_id, c.disc, c.track, c.role, c.detail, (c.person_key = ?3) AS exact_match
            FROM music_credits c
            WHERE c.collection_id = ?1
              AND c.item_id = ?2
              AND {row_soft_match_sql}
              AND (?4 IS NULL OR c.role = ?4)
            ORDER BY c.disc, c.track, c.role"
        ))
        .map_err(storage)?;
    for item_id_str in &item_ids {
        let rows = row_stmt
            .query_map(
                params![
                    collection.to_string(),
                    item_id_str,
                    trimmed_key,
                    role,
                    soft_name_key,
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, u16>(1)?,
                        row.get::<_, u16>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, bool>(5)?,
                    ))
                },
            )
            .map_err(storage)?;
        for row in rows {
            let (item_id, disc, track, role, detail, exact_match) = row.map_err(storage)?;
            out.push(MusicCreditMatchRow {
                item_id: item_id.parse().map_err(storage)?,
                disc,
                track,
                role,
                detail,
                exact_match,
            });
        }
    }
    Ok(Page {
        items: out,
        next_cursor,
    })
}
