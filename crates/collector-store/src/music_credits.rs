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
    explicit_discogs_id: Option<&str>,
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
        explicit_discogs_id,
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
            "SELECT
                c.person_key,
                MIN(c.display_name) AS display_name,
                c.role,
                MIN(c.role_label) AS role_label,
                COUNT(DISTINCT c.item_id) AS album_count,
                COUNT(CASE WHEN c.track > 0 THEN 1 END) AS track_count
            FROM music_credits c
            JOIN items i ON i.id = c.item_id
            JOIN private.grants g ON g.collection_id = c.collection_id AND g.user_id = ?1
            WHERE c.collection_id = ?2
              AND i.deleted = 0
              AND (?3 IS NULL OR c.role = ?3)
              AND (?4 = '' OR instr(c.display_name_key, ?4) > 0)
            GROUP BY c.person_key, c.role
            ORDER BY MIN(c.display_name_key), c.person_key, c.role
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
    // Page by distinct album (item_id) ordered by title_key so large credit lists
    // are never truncated silently and every returned album has all its rows.
    let mut id_stmt = db
        .prepare(
            "SELECT c.item_id
            FROM music_credits c
            JOIN items i ON i.id = c.item_id
            LEFT JOIN browse_items b ON b.id = c.item_id
            JOIN private.grants g ON g.collection_id = c.collection_id AND g.user_id = ?1
            WHERE c.collection_id = ?2
              AND i.deleted = 0
              AND c.person_key = ?3
              AND (?4 IS NULL OR c.role = ?4)
            GROUP BY c.item_id
            ORDER BY COALESCE(b.title_key, lower(i.title)), c.item_id
            LIMIT ?5 OFFSET ?6",
        )
        .map_err(storage)?;
    let mut item_ids: Vec<String> = id_stmt
        .query_map(
            params![
                user.to_string(),
                collection.to_string(),
                query.person_key.trim(),
                role,
                u32::from(limit) + 1,
                offset,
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
        .prepare(
            "SELECT c.item_id, c.disc, c.track, c.role, c.detail
            FROM music_credits c
            WHERE c.collection_id = ?1
              AND c.item_id = ?2
              AND c.person_key = ?3
              AND (?4 IS NULL OR c.role = ?4)
            ORDER BY c.disc, c.track, c.role",
        )
        .map_err(storage)?;
    for item_id_str in &item_ids {
        let rows = row_stmt
            .query_map(
                params![
                    collection.to_string(),
                    item_id_str,
                    query.person_key.trim(),
                    role,
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, u16>(1)?,
                        row.get::<_, u16>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                },
            )
            .map_err(storage)?;
        for row in rows {
            let (item_id, disc, track, role, detail) = row.map_err(storage)?;
            out.push(MusicCreditMatchRow {
                item_id: item_id.parse().map_err(storage)?,
                disc,
                track,
                role,
                detail,
            });
        }
    }
    Ok(Page {
        items: out,
        next_cursor,
    })
}
