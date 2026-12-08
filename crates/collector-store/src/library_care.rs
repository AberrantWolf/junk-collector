//! Mechanisms for private library maintenance state and indexed queries.
use super::*;
use collector_app::{
    LibraryCarePort, LibraryEntry, MetadataCareQuery, MetadataPreferences,
    UpdateMetadataPreferences,
};

pub(crate) fn install(db: &Connection) -> Result<()> {
    crate::digital_pipeline::install(db)?;
    // Superseded by the generation-fenced library cache.
    db.execute_batch("DROP TABLE IF EXISTS preparation_readiness")
        .map_err(storage)?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS metadata_health(item_id TEXT PRIMARY KEY,collection_id TEXT NOT NULL,title_key TEXT NOT NULL,reasons TEXT NOT NULL,needs_attention INTEGER NOT NULL,polish INTEGER NOT NULL,setup INTEGER NOT NULL,blocked INTEGER NOT NULL,setup_system TEXT,details TEXT,derived_token TEXT,derived_reasons TEXT NOT NULL DEFAULT '[]',derived_blocked INTEGER NOT NULL DEFAULT 0);
    CREATE TABLE IF NOT EXISTS album_group_members(item_id TEXT NOT NULL,collection_id TEXT NOT NULL,album_id TEXT NOT NULL,PRIMARY KEY(item_id,album_id));
    CREATE INDEX IF NOT EXISTS album_group_matches ON album_group_members(collection_id,album_id,item_id);
    CREATE TABLE IF NOT EXISTS metadata_language_display(item_id TEXT NOT NULL,language TEXT NOT NULL,title TEXT NOT NULL,subtitle TEXT NOT NULL,title_key TEXT NOT NULL,PRIMARY KEY(item_id,language));
    CREATE INDEX IF NOT EXISTS metadata_language_order ON metadata_language_display(language,title_key,item_id);
    CREATE INDEX IF NOT EXISTS metadata_health_attention ON metadata_health(needs_attention,collection_id,title_key,item_id);
    CREATE INDEX IF NOT EXISTS metadata_health_collection ON metadata_health(collection_id,title_key,item_id);
    CREATE INDEX IF NOT EXISTS metadata_health_polish ON metadata_health(polish,collection_id,title_key,item_id);
    DROP TABLE IF EXISTS review_derived;
    CREATE TABLE IF NOT EXISTS album_group_separations(owner_id TEXT NOT NULL,item_id TEXT NOT NULL,peer_id TEXT NOT NULL,PRIMARY KEY(owner_id,item_id,peer_id));
    CREATE INDEX IF NOT EXISTS album_group_separations_pair ON album_group_separations(item_id,peer_id);").map_err(storage)?;
    let columns = db
        .prepare("PRAGMA table_info(metadata_health)")
        .map_err(storage)?
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    for (column, decl) in [
        ("details", "TEXT"),
        ("derived_token", "TEXT"),
        ("derived_reasons", "TEXT NOT NULL DEFAULT '[]'"),
        ("derived_blocked", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        if !columns.iter().any(|c| c == column) {
            db.execute_batch(&format!(
                "ALTER TABLE metadata_health ADD COLUMN {column} {decl};"
            ))
            .map_err(storage)?;
        }
    }
    db.execute_batch("CREATE TABLE IF NOT EXISTS private.metadata_preferences(user_id TEXT PRIMARY KEY REFERENCES users(id),revision INTEGER NOT NULL,language TEXT NOT NULL);").map_err(storage)?;
    Ok(())
}
const PREPARATION_ROWS: &str = "FROM items i
            JOIN library_entry_basics basic ON basic.item_id=i.id
            JOIN library_entry_versions v ON v.item_id=i.id
            LEFT JOIN metadata_language_display d ON d.item_id=i.id AND d.language=:display
            JOIN private.grants g ON g.collection_id=i.collection_id AND g.user_id=:user AND g.role>=1
            JOIN private.users u ON u.id=g.user_id AND u.enabled=1
            LEFT JOIN private.library_dirty dirty ON dirty.item_id=i.id
            LEFT JOIN library_entries c ON c.item_id=i.id AND c.token=v.token AND c.namespace=:namespace AND c.language=:language AND c.role=g.role AND dirty.item_id IS NULL
                AND NOT EXISTS(SELECT 1 FROM captures cap JOIN private.library_dirty_captures d ON d.capture_id=cap.id WHERE cap.item_id=i.id)
            LEFT JOIN library_entry_attempts a ON a.item_id=i.id AND a.token=v.token AND a.namespace=:namespace AND a.language=:language AND a.role=g.role AND dirty.item_id IS NULL
                AND NOT EXISTS(SELECT 1 FROM captures cap JOIN private.library_dirty_captures d ON d.capture_id=cap.id WHERE cap.item_id=i.id)
            WHERE i.deleted=0 AND basic.listening=1 AND (:collection IS NULL OR i.collection_id=:collection)
            AND (:search='' OR instr(lower(COALESCE(d.title,i.title)||' '||COALESCE(d.subtitle,i.subtitle)),lower(:search))>0)";

/// The newest metadata lookup for the entry failed.
const FAILED_LOOKUP: &str = "EXISTS(SELECT 1 FROM private.jobs j WHERE j.item_id=i.id AND j.user_id=?1 AND j.kind='metadata_resolution' AND j.state='failed' AND json_extract(j.request,'$.import_id') IS NULL AND COALESCE(json_extract(j.request,'$.dismissed'),0)=0 AND (json_extract(j.request,'$.bulk_parent') IS NULL OR EXISTS(SELECT 1 FROM private.bulk_library b WHERE b.id=json_extract(j.request,'$.bulk_parent') AND b.state IN ('accepted','completed'))) AND NOT EXISTS(SELECT 1 FROM private.jobs later WHERE later.item_id=j.item_id AND later.user_id=j.user_id AND later.kind=j.kind AND (later.created_at,later.id)>(j.created_at,j.id)))";
/// Review lists put entries that are blocked first, then sort by title. With
/// nice-to-haves shown, entries that need you come before those that only
/// could be better, and an entry waiting for setup (a game catalog) comes
/// before them too: it is not a nice-to-have, so it never sits under that
/// heading. The cursor carries this whole key, so the order holds across
/// pages.
fn review_order(query: &MetadataCareQuery) -> String {
    let blocked = "h.blocked=1 OR (h.derived_blocked=1 AND EXISTS(SELECT 1 FROM library_entry_versions rv WHERE rv.item_id=h.item_id AND rv.token=h.derived_token))";
    if query.include_polish {
        format!(
            "(CASE WHEN {blocked} THEN '0' WHEN {} THEN '1' WHEN h.setup=1 THEN '2' ELSE '3' END||COALESCE(d.title_key,h.title_key))",
            needs_you_condition()
        )
    } else {
        format!("(CASE WHEN {blocked} THEN '0' ELSE '1' END||COALESCE(d.title_key,h.title_key))")
    }
}
/// Another live entry shares a proposed album identity, and the two were
/// not marked as separate.
const GROUPING_PROPOSAL: &str = "EXISTS(SELECT 1 FROM album_group_members own JOIN album_group_members peer ON peer.collection_id=own.collection_id AND peer.album_id=own.album_id AND peer.item_id<>own.item_id JOIN items sibling ON sibling.id=peer.item_id AND sibling.deleted=0 WHERE own.item_id=i.id AND NOT EXISTS(SELECT 1 FROM album_group_separations s WHERE s.item_id=own.item_id AND s.peer_id=peer.item_id))";
/// Not archived from the user's work history.
const IMPORT_SHOWN: &str = "NOT EXISTS(SELECT 1 FROM private.work_history wh WHERE wh.user_id=imports.user_id AND wh.target='import:'||imports.id AND wh.archived=1)";
/// An import of this entry is still working. Its entry is not counted under
/// Needs you until it settles.
fn import_working() -> String {
    format!(
        "EXISTS(SELECT 1 FROM private.guided_ingest_intents ga JOIN private.imports imports ON imports.id=ga.import_id WHERE ga.target_item_id=i.id AND ga.user_id=?1 AND {})",
        crate::provisional_imports::import_status_condition("active")
    )
}
/// An import of this entry stopped, waits for a choice, or lost its upload.
/// Same rule as the import list's "needs you" status.
fn import_needs_you() -> String {
    import_rows(&format!(
        "{} OR {} OR {}",
        crate::provisional_imports::IMPORT_NEEDS_YOU,
        crate::provisional_imports::IMPORT_WAITING_ROW,
        crate::provisional_imports::UPLOAD_INTERRUPTED_ROW
    ))
}
/// An import of this entry, made for it or added to it, that is not
/// cancelled and matches `condition`. One EXISTS per link, so each uses
/// its own index.
fn import_rows(condition: &str) -> String {
    format!(
        "(EXISTS(SELECT 1 FROM private.guided_ingest_intents g JOIN private.imports imports ON imports.id=g.import_id WHERE g.target_item_id=i.id AND imports.user_id=?1 AND g.cancelled=0 AND imports.phase<>'cancelled' AND ({condition}) AND {IMPORT_SHOWN}) OR EXISTS(SELECT 1 FROM private.imports imports LEFT JOIN private.guided_ingest_intents g ON g.import_id=imports.id WHERE imports.item_id=i.id AND imports.user_id=?1 AND COALESCE(g.cancelled,0)=0 AND imports.phase<>'cancelled' AND ({condition}) AND {IMPORT_SHOWN}))"
    )
}
/// The newest run of some other work on the entry failed: work that is not a
/// lookup (its own reason) and not part of an import (the import's reason).
/// An earlier failure a later run replaced is not a reason, nor is a stale
/// digital album matching job whose entry or metadata has since moved on (and
/// which cannot be retried).
const WORK_FAILED: &str = "EXISTS(SELECT 1 FROM private.jobs j WHERE j.item_id=i.id AND j.user_id=?1 AND j.state='failed' AND j.kind NOT IN ('metadata_resolution','inbox_cleanup') AND json_extract(j.request,'$.import_id') IS NULL AND NOT EXISTS(SELECT 1 FROM private.preparation_members m JOIN private.guided_ingest_intents gi ON gi.preparation_batch_id=m.batch_id WHERE m.job_id=j.id) AND NOT EXISTS(SELECT 1 FROM private.jobs later WHERE later.item_id=j.item_id AND later.user_id=j.user_id AND later.kind=j.kind AND (later.created_at,later.id)>(j.created_at,j.id)) AND (j.kind<>'digital_album_matching' OR NOT EXISTS(SELECT 1 FROM private.processing_jobs p LEFT JOIN metadata_authorities ma ON ma.id=i.id WHERE p.job_id=j.id AND (json_extract(p.frozen_input,'$.input.inventory_revision')<>i.revision OR json_extract(p.frozen_input,'$.input.metadata_revision')<>COALESCE(ma.revision,0)))))";
/// A saved file no longer matches what was imported: the newest integrity
/// check of some import failed.
const INTEGRITY_MISMATCH: &str = "EXISTS(SELECT 1 FROM evidence e WHERE e.item_id=i.id AND json_extract(e.record,'$.kind')='integrity' AND json_extract(e.record,'$.outcome')='failed' AND NOT EXISTS(SELECT 1 FROM evidence later WHERE later.item_id=e.item_id AND json_extract(later.record,'$.kind')='integrity' AND json_extract(later.record,'$.representation_ids')=json_extract(e.record,'$.representation_ids') AND json_extract(later.record,'$.created_at')>json_extract(e.record,'$.created_at')))";
/// Reasons the server works out after reading the entry's tracks (album
/// playback, how CD imports fit the release), saved for the entry's current
/// version. A saved set for an older version is never used. Ignored while an
/// import of the entry still works, as the Library does.
const DERIVED_CURRENT: &str = "(h.derived_reasons<>'[]' AND EXISTS(SELECT 1 FROM library_entry_versions rv WHERE rv.item_id=h.item_id AND rv.token=h.derived_token)";
fn playback_blocked() -> String {
    format!("({DERIVED_CURRENT}) AND NOT {})", import_working())
}

/// Every reason worked out when a list is read rather than when the entry
/// was saved, as one condition.
fn live_attention() -> String {
    format!(
        "({FAILED_LOOKUP} OR {GROUPING_PROPOSAL} OR {} OR {WORK_FAILED} OR {INTEGRITY_MISMATCH} OR {})",
        import_needs_you(),
        playback_blocked()
    )
}

/// An entry Review lists under Needs you (parameter 1 is the user): it has a
/// blocked or decision reason and no import of it is still working. A
/// curator's Library row is marked by the same rule.
pub(crate) fn needs_you_condition() -> String {
    format!(
        "((EXISTS(SELECT 1 FROM metadata_health nh WHERE nh.item_id=i.id AND nh.needs_attention=1) OR {}) AND NOT {})",
        live_attention(),
        import_working()
    )
}
/// Which of `ids` Review lists under Needs you for `user`, each with its
/// most urgent reason in Review's words. Recorded reasons and work state
/// only; nothing is read from the files.
fn needs_you_among(
    db: &Connection,
    user: UserId,
    ids: &[ItemId],
) -> Result<std::collections::HashMap<ItemId, collector_app::RowNeedsYou>> {
    let mut found = std::collections::HashMap::new();
    if ids.is_empty() {
        return Ok(found);
    }
    let sql = format!(
        "SELECT i.id,json_extract(b.record,'$.module'),COALESCE(h.reasons,'[]'),h.details FROM items i JOIN library_entry_basics b ON b.item_id=i.id LEFT JOIN metadata_health h ON h.item_id=i.id WHERE i.id IN (SELECT value FROM json_each(?2)) AND i.deleted=0 AND {}",
        needs_you_condition()
    );
    let mut stmt = db.prepare(&sql).map_err(storage)?;
    let rows = stmt
        .query_map(
            params![
                user.to_string(),
                serde_json::to_string(ids).map_err(storage)?
            ],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            },
        )
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    drop(stmt);
    for (id, module, stored, details) in rows {
        let id: ItemId = id.parse().map_err(storage)?;
        let reasons = entry_reasons(db, user, id, &module, &stored, details.as_deref())?;
        // Nice-to-haves and setup notices are not Needs you.
        let urgent = reasons
            .iter()
            .filter(|reason| {
                matches!(
                    reason.level,
                    collector_app::ReviewLevel::Blocked | collector_app::ReviewLevel::Decision
                )
            })
            .collect::<Vec<_>>();
        if let Some(first) = urgent.first() {
            found.insert(
                id,
                collector_app::RowNeedsYou {
                    label: first.label.clone(),
                    sentence: first.sentence.clone(),
                    others: (urgent.len() - 1).try_into().unwrap_or(u16::MAX),
                },
            );
        }
    }
    Ok(found)
}
/// Entries of one batch import (`intake_id`): those its imports went into.
const INTAKE_MEMBER: &str = "EXISTS(SELECT 1 FROM private.guided_ingest_intents gm WHERE gm.target_item_id=i.id AND json_extract(gm.bulk_context,'$.intake_id')=?{intake})";

/// Shared SQL predicates for MusicBrainz adoption and v5 details coverage.
/// Kept in one place so `metadata_coverage_summary`, `review_filter`, and
/// `metadata_care_entries` can never disagree.
const MUSICBRAINZ_ADOPTED_SQL: &str = "EXISTS(SELECT 1 FROM metadata_authorities ma WHERE ma.id=i.id AND json_extract(ma.record,'$.display.resolution')!='tentative' AND json_extract(ma.record,'$.display.candidate.provider')='org.junk.providers.musicbrainz')";

const MUSICBRAINZ_DETAILS_FETCHED_SQL: &str = "EXISTS(SELECT 1 FROM metadata_authorities ma JOIN metadata_candidates mc ON mc.item_id=ma.id AND mc.collection_id=ma.collection_id AND json_extract(mc.record,'$.identity.provider')=json_extract(ma.record,'$.display.candidate.provider') AND json_extract(mc.record,'$.identity.provider_record_id')=json_extract(ma.record,'$.display.candidate.provider_record_id') AND COALESCE(json_extract(mc.record,'$.identity.provider_record_version'),'')=COALESCE(json_extract(ma.record,'$.display.candidate.provider_record_version'),'') WHERE ma.id=i.id AND json_extract(ma.record,'$.display.resolution')!='tentative' AND json_extract(ma.record,'$.display.candidate.provider')='org.junk.providers.musicbrainz' AND COALESCE(json_extract(mc.record,'$.observation.details_fetched'),0)=1)";

const MUSICBRAINZ_UPDATED_AT_SQL: &str = "(SELECT MAX(json_extract(mr.record,'$.observed_at')) FROM metadata_refreshes mr WHERE mr.collection_id=i.collection_id AND mr.item_id=i.id AND EXISTS(SELECT 1 FROM json_each(mr.record,'$.candidates') c WHERE json_extract(c.value,'$.identity.provider')='org.junk.providers.musicbrainz'))";

const DISCOGS_LINKED_SQL: &str = "(NOT EXISTS(SELECT 1 FROM metadata_authorities ma WHERE ma.id=i.id AND COALESCE(json_extract(ma.record,'$.authority.domain_overrides.payload.discogs_detached'),0)=1) AND (EXISTS(SELECT 1 FROM metadata_authorities ma WHERE ma.id=i.id AND COALESCE(json_extract(ma.record,'$.authority.domain_overrides.payload.discogs_release_id'),'')!='') OR EXISTS(SELECT 1 FROM metadata_authorities ma JOIN metadata_candidates mc ON mc.item_id=ma.id AND mc.collection_id=ma.collection_id AND json_extract(mc.record,'$.identity.provider')=json_extract(ma.record,'$.display.candidate.provider') AND json_extract(mc.record,'$.identity.provider_record_id')=json_extract(ma.record,'$.display.candidate.provider_record_id') AND COALESCE(json_extract(mc.record,'$.identity.provider_record_version'),'')=COALESCE(json_extract(ma.record,'$.display.candidate.provider_record_version'),'') WHERE ma.id=i.id AND json_extract(ma.record,'$.display.resolution')!='tentative' AND json_extract(ma.record,'$.display.candidate.provider')='org.junk.providers.musicbrainz' AND EXISTS(SELECT 1 FROM json_each(COALESCE(json_extract(mc.record,'$.observation.external_urls'),'[]')) u WHERE lower(COALESCE(json_extract(u.value,'$.kind'),''))='discogs' AND instr(lower(COALESCE(json_extract(u.value,'$.url'),'')),'/release/')>0))))";

// Checks whether a Discogs candidate exists for the album's *currently linked* Discogs release ID
// (explicit domain_overrides.discogs_release_id when set, else the adopted MusicBrainz Discogs URL),
// and false when Discogs is detached.
const DISCOGS_FETCHED_SQL: &str = "(NOT EXISTS(SELECT 1 FROM metadata_authorities ma WHERE ma.id=i.id AND COALESCE(json_extract(ma.record,'$.authority.domain_overrides.payload.discogs_detached'),0)=1) AND EXISTS(SELECT 1 FROM metadata_candidates dc WHERE dc.collection_id=i.collection_id AND dc.item_id=i.id AND json_extract(dc.record,'$.identity.provider')='org.junk.providers.discogs' AND (EXISTS(SELECT 1 FROM metadata_authorities ma WHERE ma.id=i.id AND json_extract(ma.record,'$.authority.domain_overrides.payload.discogs_release_id')=json_extract(dc.record,'$.identity.provider_record_id')) OR (NOT EXISTS(SELECT 1 FROM metadata_authorities ma WHERE ma.id=i.id AND COALESCE(json_extract(ma.record,'$.authority.domain_overrides.payload.discogs_release_id'),'')!='') AND EXISTS(SELECT 1 FROM metadata_authorities ma JOIN metadata_candidates mc ON mc.item_id=ma.id AND mc.collection_id=ma.collection_id AND json_extract(mc.record,'$.identity.provider')=json_extract(ma.record,'$.display.candidate.provider') AND json_extract(mc.record,'$.identity.provider_record_id')=json_extract(ma.record,'$.display.candidate.provider_record_id') AND COALESCE(json_extract(mc.record,'$.identity.provider_record_version'),'')=COALESCE(json_extract(ma.record,'$.display.candidate.provider_record_version'),'') WHERE ma.id=i.id AND json_extract(ma.record,'$.display.resolution')!='tentative' AND json_extract(ma.record,'$.display.candidate.provider')='org.junk.providers.musicbrainz' AND EXISTS(SELECT 1 FROM json_each(COALESCE(json_extract(mc.record,'$.observation.external_urls'),'[]')) u WHERE lower(COALESCE(json_extract(u.value,'$.kind'),''))='discogs' AND instr(lower(COALESCE(json_extract(u.value,'$.url'),'')),'/release/'||json_extract(dc.record,'$.identity.provider_record_id'))>0))))))";

impl LibraryCarePort for Store {
    fn metadata_item_scope(&self, item: ItemId) -> Result<CollectionId> {
        let raw: Option<String> = self
            .read_db()?
            .query_row(
                "SELECT collection_id FROM items WHERE id=?",
                [item.to_string()],
                |r| r.get(0),
            )
            .optional()
            .map_err(storage)?;
        raw.ok_or(Error::NotFound)?.parse().map_err(storage)
    }
    fn metadata_read_clock(&self, item: ItemId) -> Result<String> {
        self.read_db()?
            .query_row(
                "SELECT COALESCE((SELECT token FROM library_entry_versions WHERE item_id=?1),'')||':'||(SELECT token FROM private.metadata_read_clock)",
                [item.to_string()],
                |r| r.get(0),
            )
            .map_err(storage)
    }
    fn library_item_scope(&self, item: ItemId) -> Result<CollectionId> {
        let db = self.read_db()?;
        let raw: String = db
            .query_row(
                "SELECT collection_id FROM items WHERE id=? AND deleted=0",
                [item.to_string()],
                |r| r.get(0),
            )
            .optional()
            .map_err(storage)?
            .ok_or(Error::NotFound)?;
        raw.parse().map_err(storage)
    }
    fn library_track_count(
        &self,
        item: ItemId,
        namespace: &str,
        language: &str,
        role: Role,
    ) -> Result<Option<(String, u64)>> {
        let db = self.read_db()?;
        db.query_row("SELECT t.token,json_array_length(t.record) FROM library_track_entries t JOIN library_entry_versions v ON v.item_id=t.item_id AND v.token=t.token WHERE t.item_id=? AND t.namespace=? AND t.language=? AND t.role=?",params![item.to_string(),namespace,language,role as u8], |r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(storage)
    }
    fn library_track_cache(
        &self,
        item: ItemId,
        namespace: &str,
        language: &str,
        role: Role,
    ) -> Result<Option<(String, Vec<collector_app::MusicTrackAvailability>)>> {
        let db = self.read_db()?;
        let row: Option<(String,String)> = db.query_row("SELECT t.token,t.record FROM library_track_entries t JOIN library_entry_versions v ON v.item_id=t.item_id AND v.token=t.token WHERE t.item_id=? AND t.namespace=? AND t.language=? AND t.role=?", params![item.to_string(),namespace,language,role as u8], |r| Ok((r.get(0)?,r.get(1)?))).optional().map_err(storage)?;
        drop(db);
        row.map(|(token, raw)| Ok((token, serde_json::from_str(&raw).map_err(storage)?)))
            .transpose()
    }
    fn cache_library_tracks(
        &self,
        namespace: &str,
        language: &str,
        role: Role,
        generation: &str,
        entry: &collector_app::LibraryEntry,
        tracks: &[collector_app::MusicTrackAvailability],
    ) -> Result<()> {
        let raw = serde_json::to_string(tracks).map_err(storage)?;
        let db = lock(&self.db)?;
        db.execute("INSERT OR REPLACE INTO library_track_entries SELECT ?1,?2,?3,?4,token,?6 FROM library_entry_versions WHERE item_id=?1 AND token=?5", params![entry.id.to_string(),namespace,language,role as u8,generation,raw]).map_err(storage)?;
        db.execute(
            "DELETE FROM library_track_entries WHERE item_id=? AND namespace<>?",
            params![entry.id.to_string(), namespace],
        )
        .map_err(storage)?;
        Ok(())
    }
    fn library_revision(&self) -> Result<String> {
        crate::library::revision(&*self.read_db()?)
    }
    fn library_read_revisions(&self) -> Result<(String, String)> {
        let db = self.read_db()?;
        let tx = db.unchecked_transaction().map_err(storage)?;
        let catalog = crate::library::revision(&tx)?;
        let membership = crate::library::cursor_revision(&tx)?;
        Ok((catalog, membership))
    }
    fn library_count(
        &self,
        user: UserId,
        query: BrowseQuery,
        namespace: &str,
        language: &str,
    ) -> Result<u64> {
        let db = self.read_db()?;
        let tx = db.unchecked_transaction().map_err(storage)?;
        crate::browse::count(&tx, user, query, namespace, language)
    }

    fn next_library_entry_build(
        &self,
        namespace: &str,
    ) -> Result<Option<collector_app::LibraryEntryBuild>> {
        crate::library::next_build(&*lock(&self.db)?, namespace, self.clock.now().timestamp())
    }
    fn defer_library_entry_build(
        &self,
        namespace: &str,
        build: &collector_app::LibraryEntryBuild,
    ) -> Result<()> {
        crate::library::defer(
            &*lock(&self.db)?,
            namespace,
            build,
            self.clock.now().timestamp(),
        )
    }
    fn library_entry_sources(
        &self,
        user: UserId,
        query: BrowseQuery,
        namespace: &str,
        language: &str,
        ids: Option<&[ItemId]>,
        needs_you: bool,
    ) -> Result<Page<collector_app::LibraryEntrySource>> {
        let db = self.read_db()?;
        let tx = db.unchecked_transaction().map_err(storage)?;
        let page = browse::rows(&tx, user, query, Some((namespace, language)), ids)?;
        // Read in the same transaction, so the mark matches the rows.
        let curated = page
            .items
            .iter()
            .filter(|row| needs_you && row.role >= Role::Curator)
            .map(|row| row.id)
            .collect::<Vec<_>>();
        let mut needs_you = needs_you_among(&tx, user, &curated)?;
        drop(tx);
        drop(db);
        crate::library::sources(page, &mut needs_you)
    }
    fn cache_library_entry(
        &self,
        namespace: &str,
        language: &str,
        role: Role,
        generation: &str,
        entry: &collector_app::LibraryEntry,
    ) -> Result<bool> {
        crate::library::cache(
            &*lock(&self.db)?,
            namespace,
            language,
            role,
            generation,
            entry,
        )
    }
    fn digital_matching_jobs(
        &self,
        user: UserId,
        item: ItemId,
    ) -> Result<Vec<collector_app::JobRecord>> {
        let ids = {
            let db = self.read_db()?;
            let mut stmt=db.prepare("SELECT id FROM private.jobs WHERE user_id=? AND item_id=? AND kind='digital_album_matching' ORDER BY CASE WHEN state IN ('queued','running','cancel_requested') THEN 0 ELSE 1 END,rowid DESC LIMIT 5").map_err(storage)?;
            stmt.query_map(params![user.to_string(), item.to_string()], |r| {
                r.get::<_, String>(0)
            })
            .map_err(storage)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(storage)?
        };
        ids.into_iter()
            .map(|id| self.job_record(id.parse().map_err(storage)?, user))
            .collect()
    }
    fn cd_check_jobs(&self, user: UserId, item: ItemId) -> Result<Vec<collector_app::JobRecord>> {
        let ids = {
            let db = self.read_db()?;
            let mut stmt=db.prepare("SELECT id FROM private.jobs WHERE user_id=? AND item_id=? AND kind='accuraterip_check' ORDER BY CASE WHEN state IN ('queued','running','cancel_requested') THEN 0 ELSE 1 END,rowid DESC LIMIT 5").map_err(storage)?;
            stmt.query_map(params![user.to_string(), item.to_string()], |r| {
                r.get::<_, String>(0)
            })
            .map_err(storage)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(storage)?
        };
        ids.into_iter()
            .map(|id| self.job_record(id.parse().map_err(storage)?, user))
            .collect()
    }
    fn cd_settings(&self, collection: CollectionId) -> Result<collector_app::CdLibrarySettings> {
        crate::library_settings::read_cd_settings(&*self.read_db()?, collection)
    }
    fn save_cd_settings(
        &self,
        collection: CollectionId,
        command: &collector_app::UpdateCdLibrarySettings,
    ) -> Result<collector_app::CdLibrarySettings> {
        self.save_cd_settings_record(collection, command)
    }
    fn metadata_resolution_jobs(
        &self,
        user: UserId,
        item: ItemId,
    ) -> Result<Vec<collector_app::MetadataResolutionRecord>> {
        let mut rows = {
            let db = self.read_db()?;
            // Keep active work in the bounded window; present that window in admission order.
            // Project only the lookup, never deserialize a full frozen source inventory on polling.
            let mut stmt=db.prepare("SELECT j.id,j.rowid,json_extract(p.frozen_input,'$.input.acquisition.request.provider'),json_extract(p.frozen_input,'$.input.acquisition.request.query'),(COALESCE(json_extract(j.request,'$.dismissed'),0)<>0 OR json_extract(j.request,'$.import_id') IS NOT NULL OR (json_extract(j.request,'$.bulk_parent') IS NOT NULL AND NOT EXISTS(SELECT 1 FROM private.bulk_library b WHERE b.id=json_extract(j.request,'$.bulk_parent') AND b.state IN ('accepted','completed')))) FROM private.jobs j JOIN private.processing_jobs p ON p.job_id=j.id WHERE j.user_id=? AND j.item_id=? AND j.kind='metadata_resolution' ORDER BY CASE WHEN j.state IN ('queued','running','cancel_requested') THEN 0 ELSE 1 END,j.rowid DESC LIMIT 25").map_err(storage)?;
            stmt.query_map(params![user.to_string(), item.to_string()], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, bool>(4)?,
                ))
            })
            .map_err(storage)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(storage)?
        };
        rows.sort_by_key(|row| std::cmp::Reverse(row.1));
        rows.into_iter()
            .map(|(id, _, provider, query, dismissed)| {
                Ok(collector_app::MetadataResolutionRecord {
                    job: self.job_record(id.parse().map_err(storage)?, user)?,
                    provider: ModuleId(provider),
                    query: RawJson::from_json(query)?,
                    dismissed,
                })
            })
            .collect()
    }
    fn metadata_care_items(&self, user: UserId, query: &MetadataCareQuery) -> Result<Page<Item>> {
        let limit = query.limit.unwrap_or(50);
        if !(1..=200).contains(&limit) {
            return Err(Error::Invalid(
                "metadata query page must be 1–200 entries".into(),
            ));
        }
        let language = self
            .metadata_preferences(user)?
            .language
            .as_str()
            .split('-')
            .next()
            .unwrap_or("en")
            .to_ascii_lowercase();
        let scope = Digest::sha256(
            &serde_json::to_vec(&(
                user,
                &language,
                query.collection_id,
                &query.search,
                query.reason,
                query.needs_attention,
                query.level,
                &query.setup_system,
                query.intake_id,
                query.include_polish,
                &query.module,
                query.item_id,
                query.metadata_status,
            ))
            .map_err(storage)?,
        )
        .hex;
        let cursor = if let Some(raw) = &query.cursor {
            if raw.len() > 32768 {
                return Err(Error::Invalid("metadata cursor is too large".into()));
            }
            let (saved, title, id): (String, String, String) = serde_json::from_slice(
                &hex::decode(raw).map_err(|_| Error::Invalid("invalid metadata cursor".into()))?,
            )
            .map_err(|_| Error::Invalid("invalid metadata cursor".into()))?;
            if saved != scope || id.parse::<ItemId>().is_err() {
                return Err(Error::Conflict);
            }
            Some((title, id))
        } else {
            None
        };
        let order = review_order(query);
        let filter = review_filter(query, 10, 11, 12);
        let db = self.read_db()?;
        let sql = format!(
            "SELECT i.record,{order} FROM metadata_health h JOIN items i ON i.id=h.item_id LEFT JOIN metadata_language_display d ON d.item_id=i.id AND d.language=?9 JOIN private.grants g ON g.collection_id=h.collection_id AND g.user_id=?1 AND g.role>=1 WHERE i.deleted=0 AND {filter} AND (?4='' OR instr(lower(COALESCE(d.title,i.title)||' '||COALESCE(d.subtitle,i.subtitle)),lower(?4))>0) AND (?5=0 OR ({order},i.id)>(?6,?7)) ORDER BY {order},i.id LIMIT ?8"
        );
        let mut stmt = db.prepare(&sql).map_err(storage)?;
        let mut rows = stmt
            .query(params![
                user.to_string(),
                query.collection_id.map(|id| id.to_string()),
                query.needs_attention,
                query.search,
                cursor.is_some(),
                cursor.as_ref().map(|value| value.0.as_str()).unwrap_or(""),
                cursor.as_ref().map(|value| value.1.as_str()).unwrap_or(""),
                u32::from(limit) + 1,
                language,
                query.setup_system,
                query.intake_id.map(|id| id.to_string()),
                query.module.as_ref().map(|module| module.0.as_str())
            ])
            .map_err(storage)?;
        let mut items = Vec::new();
        let mut last = None;
        let mut more = false;
        while let Some(row) = rows.next().map_err(storage)? {
            if items.len() == usize::from(limit) {
                more = true;
                break;
            }
            let item: Item = serde_json::from_str(&row.get::<_, String>(0).map_err(storage)?)
                .map_err(storage)?;
            last = Some((
                scope.clone(),
                row.get::<_, String>(1).map_err(storage)?,
                item.id.to_string(),
            ));
            items.push(item);
        }
        let next_cursor = if more {
            last.map(|value| serde_json::to_vec(&value).map(hex::encode).map_err(storage))
                .transpose()?
        } else {
            None
        };
        Ok(Page { items, next_cursor })
    }

    fn review_counts(
        &self,
        user: UserId,
        filter: &collector_app::ReviewCountsQuery,
    ) -> Result<collector_app::ReviewCounts> {
        let collection = filter.collection_id;
        let intake = filter.intake_id;
        let member = INTAKE_MEMBER.replace("{intake}", "3");
        let done = done_recently_condition();
        let live = live_attention();
        let language = self
            .metadata_preferences(user)?
            .language
            .as_str()
            .split('-')
            .next()
            .unwrap_or("en")
            .to_ascii_lowercase();
        // The Needs you rows are counted under the very conditions the list
        // reads them with (`review_filter` and the same name search), with
        // and without nice-to-haves, so a count never disagrees with its rows.
        let list = MetadataCareQuery {
            collection_id: collection,
            search: filter.search.clone(),
            reason: filter.reason,
            level: None,
            needs_attention: true,
            setup_system: filter.setup_system.clone(),
            intake_id: intake,
            include_polish: false,
            metadata_status: None,
            module: filter.module.clone(),
            item_id: None,
            cursor: None,
            limit: None,
        };
        let entry_scope = review_scope(&list, 6, 3, 7);
        let needs = review_attention(&list);
        let with_polish = review_attention(&MetadataCareQuery {
            include_polish: true,
            ..list.clone()
        });
        let db = self.read_db()?;
        let sql = format!(
            "WITH f AS MATERIALIZED (SELECT {needs} AS needs,{with_polish} AS wide FROM metadata_health h JOIN items i ON i.id=h.item_id LEFT JOIN metadata_language_display d ON d.item_id=i.id AND d.language=?5 JOIN private.grants g ON g.collection_id=h.collection_id AND g.user_id=?1 AND g.role>=1 JOIN private.users u ON u.id=g.user_id AND u.enabled=1 JOIN library_entry_basics b ON b.item_id=i.id WHERE i.deleted=0 AND {entry_scope} AND (?4='' OR instr(lower(COALESCE(d.title,i.title)||' '||COALESCE(d.subtitle,i.subtitle)),lower(?4))>0)) SELECT COALESCE(sum(needs),0),COALESCE(sum(wide AND NOT needs),0) FROM f"
        );
        let setup_sql = format!(
            "SELECT COALESCE(sum(h.setup),0) FROM metadata_health h JOIN items i ON i.id=h.item_id JOIN private.grants g ON g.collection_id=h.collection_id AND g.user_id=?1 AND g.role>=1 JOIN private.users u ON u.id=g.user_id AND u.enabled=1 WHERE i.deleted=0 AND (?2 IS NULL OR h.collection_id=?2) AND (?3 IS NULL OR {member})"
        );
        let done_sql = format!(
            "SELECT count(*) FROM metadata_health h JOIN items i ON i.id=h.item_id JOIN private.grants g ON g.collection_id=h.collection_id AND g.user_id=?1 AND g.role>=1 JOIN private.users u ON u.id=g.user_id AND u.enabled=1 WHERE i.deleted=0 AND (?2 IS NULL OR h.collection_id=?2) AND (?3 IS NULL OR {member}) AND NOT (h.needs_attention=1 OR {live}) AND {done}"
        );
        let now = self.clock.now().timestamp();
        let scope = params![
            user.to_string(),
            collection.map(|id| id.to_string()),
            intake.map(|id| id.to_string()),
            now - DONE_RECENTLY_SECONDS
        ];
        let imports = |condition: &str, search: &str, module: Option<&str>| -> Result<u64> {
            db.query_row(
                &format!(
                    "SELECT count(*) FROM private.imports imports WHERE imports.user_id=?1 AND (?2 IS NULL OR imports.collection_id=?2) AND (?3 IS NULL OR EXISTS(SELECT 1 FROM private.intake_members m WHERE m.import_id=imports.id AND m.intake_id=?3)) AND {IMPORT_SHOWN} AND {condition} AND {} AND (?5 IS NULL OR {})",
                    crate::provisional_imports::IMPORT_NAME_SEARCH.replace("{search}", "4"),
                    crate::provisional_imports::IMPORT_COLLECTION_TYPE.replace("{module}", "5")
                ),
                params![
                    user.to_string(),
                    collection.map(|id| id.to_string()),
                    intake.map(|id| id.to_string()),
                    search,
                    module
                ],
                |row| row.get::<_, i64>(0),
            )
            .map(|value| value.max(0) as u64)
            .map_err(storage)
        };
        // Imports that never became an entry follow the search (by folder
        // name) and the reason filter (by their own reason), as their rows
        // do; a catalog wait is about entries only.
        let lone_imports = if filter.setup_system.is_some() {
            0
        } else {
            imports(
                &crate::provisional_imports::attention_without_entry(filter.reason),
                &filter.search,
                filter.module.as_ref().map(|module| module.0.as_str()),
            )?
        };
        let working = imports(
            &crate::provisional_imports::import_status_condition("active"),
            "",
            None,
        )?;
        let done_recently = db
            .query_row(&done_sql, scope, |row| row.get::<_, i64>(0))
            .map_err(storage)?
            .max(0) as u64;
        let setup = db
            .query_row(
                &setup_sql,
                params![
                    user.to_string(),
                    collection.map(|id| id.to_string()),
                    intake.map(|id| id.to_string())
                ],
                |row| row.get::<_, i64>(0),
            )
            .map_err(storage)?
            .max(0) as u64;
        db.query_row(
            &sql,
            params![
                user.to_string(),
                collection.map(|id| id.to_string()),
                intake.map(|id| id.to_string()),
                filter.search,
                language,
                filter.setup_system,
                filter.module.as_ref().map(|module| module.0.as_str())
            ],
            |row| {
                let entries = row.get::<_, i64>(0)?.max(0) as u64;
                let nice = row.get::<_, i64>(1)?.max(0) as u64;
                Ok(collector_app::ReviewCounts {
                    needs_you: entries + lone_imports,
                    needs_you_entries: entries,
                    needs_you_imports: lone_imports,
                    nice_to_haves: nice,
                    needs_you_with_polish: entries + nice + lone_imports,
                    setup,
                    working,
                    done_recently,
                    setup_systems: vec![],
                })
            },
        )
        .map_err(storage)
        .and_then(|mut counts| {
            let mut statement = db
                .prepare(&format!("SELECT h.setup_system,count(*) FROM metadata_health h JOIN items i ON i.id=h.item_id JOIN private.grants g ON g.collection_id=h.collection_id AND g.user_id=?1 AND g.role>=1 JOIN private.users u ON u.id=g.user_id AND u.enabled=1 WHERE i.deleted=0 AND h.setup_system IS NOT NULL AND (?2 IS NULL OR h.collection_id=?2) AND (?3 IS NULL OR {member}) GROUP BY 1 ORDER BY 2 DESC,1"))
                .map_err(storage)?;
            counts.setup_systems = statement
                .query_map(
                    params![
                        user.to_string(),
                        collection.map(|id| id.to_string()),
                        intake.map(|id| id.to_string())
                    ],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
                )
                .map_err(storage)?
                .map(|row| {
                    let (key, entries) = row.map_err(storage)?;
                    Ok(collector_app::SetupSystemCount {
                        systems: collector_app::catalog_wait_names(&key),
                        key,
                        entries: entries.max(0) as u64,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(counts)
        })
    }

    fn partial_saved_format(&self, item: ItemId) -> Result<bool> {
        partial_saved_format(&*self.read_db()?, item)
    }

    fn live_review_reasons(
        &self,
        user: UserId,
        item: ItemId,
        module: &str,
    ) -> Result<
        Vec<(
            collector_app::MetadataReviewReason,
            collector_app::ReviewReasonFacts,
        )>,
    > {
        live_reasons(&*self.read_db()?, user, item, module)
    }

    fn entry_import_working(&self, user: UserId, item: ItemId) -> Result<bool> {
        self.read_db()?
            .prepare_cached(&format!(
                "SELECT {} FROM items i WHERE i.id=?2 AND ?1 IS NOT NULL",
                import_working()
            ))
            .map_err(storage)?
            .query_row(params![user.to_string(), item.to_string()], |row| {
                row.get(0)
            })
            .optional()
            .map_err(storage)
            .map(|working| working.unwrap_or(false))
    }

    fn save_derived_review_reasons(
        &self,
        item: ItemId,
        generation: &str,
        reasons: &[(
            collector_app::MetadataReviewReason,
            collector_app::StoredReasonFacts,
        )],
        blocked: bool,
    ) -> Result<()> {
        lock(&self.db)?
            .execute(
                "UPDATE metadata_health SET derived_token=?2,derived_reasons=?3,derived_blocked=?4
                 WHERE item_id=?1 AND EXISTS(SELECT 1 FROM library_entry_versions WHERE item_id=?1 AND token=?2)",
                params![
                    item.to_string(),
                    generation,
                    serde_json::to_string(reasons).map_err(storage)?,
                    blocked
                ],
            )
            .map_err(storage)?;
        Ok(())
    }

    fn any_separated(&self, items: &[ItemId]) -> Result<bool> {
        self.read_db()?
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM album_group_separations s WHERE s.item_id IN (SELECT value FROM json_each(?1)) AND s.peer_id IN (SELECT value FROM json_each(?1)))",
                [serde_json::to_string(items).map_err(storage)?],
                |row| row.get(0),
            )
            .map_err(storage)
    }

    fn review_done(
        &self,
        user: UserId,
        query: &collector_app::ReviewDoneQuery,
    ) -> Result<Page<collector_app::ReviewDoneEntry>> {
        let limit = query.limit.unwrap_or(50);
        let cursor = match &query.cursor {
            Some(raw) if raw.len() <= 4096 => Some(
                serde_json::from_slice::<(i64, String)>(
                    &hex::decode(raw).map_err(|_| Error::Invalid("invalid cursor".into()))?,
                )
                .map_err(|_| Error::Invalid("invalid cursor".into()))?,
            ),
            Some(_) => return Err(Error::Invalid("invalid cursor".into())),
            None => None,
        };
        let needs = needs_you_condition();
        let done = done_recently_condition();
        let member = INTAKE_MEMBER.replace("{intake}", "3");
        let added = crate::provisional_imports::import_status_condition("added");
        let db = self.read_db()?;
        // Newest finish first; the finish time is the latest settled import.
        let sql = format!(
            "SELECT i.id,i.collection_id,COALESCE(b.record,'{{}}'),i.title,i.subtitle,json_extract(i.record,'$.domain.module'),(SELECT max(g2.updated_at) FROM private.guided_ingest_intents g2 JOIN private.imports imports ON imports.id=g2.import_id WHERE g2.target_item_id=i.id AND g2.user_id=?1 AND {added}) AS finished,(SELECT count(*) FROM private.guided_ingest_intents g3 JOIN private.imports imports ON imports.id=g3.import_id WHERE g3.target_item_id=i.id AND g3.user_id=?1 AND {added}),COALESCE(d.title,i.title),COALESCE(d.subtitle,i.subtitle) FROM metadata_health h JOIN items i ON i.id=h.item_id JOIN private.grants g ON g.collection_id=i.collection_id AND g.user_id=?1 AND g.role>=1 JOIN private.users u ON u.id=g.user_id AND u.enabled=1 LEFT JOIN library_entry_basics b ON b.item_id=i.id LEFT JOIN metadata_language_display d ON d.item_id=i.id AND d.language=?7 WHERE i.deleted=0 AND (?2 IS NULL OR i.collection_id=?2) AND (?3 IS NULL OR {member}) AND {done} AND NOT {needs} AND (?5=0 OR (finished,i.id)<(?6,?8)) ORDER BY finished DESC,i.id DESC LIMIT {}",
            u32::from(limit) + 1
        );
        let language = self
            .metadata_preferences(user)?
            .language
            .as_str()
            .split('-')
            .next()
            .unwrap_or("en")
            .to_ascii_lowercase();
        let mut statement = db.prepare(&sql).map_err(storage)?;
        let rows = statement
            .query_map(
                params![
                    user.to_string(),
                    query.collection_id.map(|id| id.to_string()),
                    query.intake_id.map(|id| id.to_string()),
                    self.clock.now().timestamp() - DONE_RECENTLY_SECONDS,
                    cursor.is_some(),
                    cursor.as_ref().map_or(0, |value| value.0),
                    language,
                    cursor.as_ref().map_or("", |value| value.1.as_str()),
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, i64>(6)?,
                        row.get::<_, i64>(7)?,
                        row.get::<_, String>(8)?,
                        row.get::<_, String>(9)?,
                    ))
                },
            )
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?;
        let more = rows.len() > usize::from(limit);
        let mut items = Vec::new();
        for (id, collection, basic, module, finished, imports, title, subtitle) in
            rows.into_iter().take(usize::from(limit))
        {
            let artwork = serde_json::from_str::<collector_app::LibraryEntry>(&basic)
                .ok()
                .and_then(|entry| entry.artwork);
            items.push(collector_app::ReviewDoneEntry {
                id: id.parse().map_err(storage)?,
                collection_id: collection.parse().map_err(storage)?,
                module: ModuleId(module),
                title,
                subtitle,
                artwork,
                imports: u32::try_from(imports.max(0)).unwrap_or(u32::MAX),
                finished_at: chrono::DateTime::from_timestamp(finished, 0)
                    .ok_or_else(|| Error::Storage("invalid finish time".into()))?,
            });
        }
        let next_cursor = if more {
            items
                .last()
                .map(|item| {
                    serde_json::to_vec(&(item.finished_at.timestamp(), item.id.to_string()))
                        .map(hex::encode)
                        .map_err(storage)
                })
                .transpose()?
        } else {
            None
        };
        Ok(Page { items, next_cursor })
    }

    fn intake_review_groups(
        &self,
        user: UserId,
        intake: JobId,
    ) -> Result<collector_app::IntakeReviewGroups> {
        const SHOWN: usize = 200;
        let needs = needs_you_condition();
        let member = INTAKE_MEMBER.replace("{intake}", "2");
        let active = crate::provisional_imports::import_status_condition("active");
        let db = self.read_db()?;
        let params = params![user.to_string(), intake.to_string()];
        // Entries: needing you, or finished (no import of theirs still working).
        let mut statement = db
            .prepare(&format!("SELECT i.id,{needs},EXISTS(SELECT 1 FROM private.guided_ingest_intents ga JOIN private.imports imports ON imports.id=ga.import_id WHERE ga.target_item_id=i.id AND ga.user_id=?1 AND {active}) FROM metadata_health h JOIN items i ON i.id=h.item_id JOIN private.grants g ON g.collection_id=i.collection_id AND g.user_id=?1 AND g.role>=1 WHERE i.deleted=0 AND {member} ORDER BY i.id"))
            .map_err(storage)?;
        let entries = statement
            .query_map(params, |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, bool>(1)?,
                    row.get::<_, bool>(2)?,
                ))
            })
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?;
        let mut groups = collector_app::IntakeReviewGroups::default();
        for (id, needs, working) in entries {
            let id: ItemId = id.parse().map_err(storage)?;
            if needs {
                groups.needs_you_count += 1;
                if groups.needs_you.len() < SHOWN {
                    groups.needs_you.push(id);
                }
            } else if !working {
                groups.added_count += 1;
                if groups.added.len() < SHOWN {
                    groups.added.push(id);
                }
            }
        }
        let imports = |status: &str| -> Result<Vec<ImportId>> {
            let mut statement = db
                .prepare(&format!(
                    "SELECT imports.id FROM private.imports imports JOIN private.intake_members m ON m.import_id=imports.id AND m.intake_id=?2 WHERE imports.user_id=?1 AND {IMPORT_SHOWN} AND {} ORDER BY imports.id",
                    crate::provisional_imports::import_status_condition(status)
                ))
                .map_err(storage)?;
            statement
                .query_map(params![user.to_string(), intake.to_string()], |row| {
                    row.get::<_, String>(0)
                })
                .map_err(storage)?
                .map(|row| row.map_err(storage)?.parse().map_err(storage))
                .collect()
        };
        let lone = imports("attention_without_entry")?;
        groups.needs_you_imports_count = lone.len() as u64;
        groups.needs_you_imports = lone.into_iter().take(SHOWN).collect();
        let working = imports("active")?;
        groups.working_count = working.len() as u64;
        groups.working = working.into_iter().take(SHOWN).collect();
        Ok(groups)
    }

    fn saved_format_albums(
        &self,
        user: UserId,
        query: &collector_app::SavedFormatsQuery,
    ) -> Result<collector_app::SavedFormatsPage> {
        let limit = usize::from(query.limit.unwrap_or(50).clamp(1, 100));
        let (codec, bitrate): (Option<String>, Option<i64>) = match query.format.as_deref() {
            None | Some("") => (None, None),
            Some("flac") => (Some("flac".into()), None),
            Some(value) => match value.strip_prefix("opus:").and_then(|v| v.parse().ok()) {
                Some(kbps) => (Some("opus".into()), Some(kbps)),
                None => return Err(Error::Invalid("unknown saved format".into())),
            },
        };
        let requested = query
            .requested_by
            .map(|value| serde_json::to_value(value).map_err(storage))
            .transpose()?
            .and_then(|value| value.as_str().map(String::from));
        let cursor = match &query.cursor {
            Some(raw) if raw.len() <= 4096 => Some(
                serde_json::from_slice::<(String, String)>(
                    &hex::decode(raw).map_err(|_| Error::Invalid("invalid cursor".into()))?,
                )
                .map_err(|_| Error::Invalid("invalid cursor".into()))?,
            ),
            Some(_) => return Err(Error::Invalid("invalid cursor".into())),
            None => None,
        };
        // Saved formats are representations derived from an original. Filters
        // read catalog rows only; no payload is opened.
        // Only copies made here (they have a conversion recipe) are listed.
        let saved = "json_extract(r.value,'$.source') IS NOT NULL AND json_extract(r.value,'$.profile') IS NOT NULL AND EXISTS(SELECT 1 FROM conversion_recipes cr WHERE cr.id=json_extract(r.value,'$.id') AND cr.collection_id=i.collection_id) AND (?4 IS NULL OR json_extract(r.value,'$.profile.codec')=?4) AND (?5 IS NULL OR json_extract(r.value,'$.profile.bitrate_kbps')=?5) AND (?6 IS NULL OR json_extract(r.value,'$.requested_by')=?6)";
        let scope = "i.deleted=0 AND (?2 IS NULL OR i.collection_id=?2) AND (?9 IS NULL OR i.id=?9) AND (?3='' OR instr(lower(i.title||' '||i.subtitle),lower(?3))>0)";
        let grants = "JOIN private.grants g ON g.collection_id=i.collection_id AND g.user_id=?1 AND g.role>=1 JOIN private.users u ON u.id=g.user_id AND u.enabled=1";
        let db = self.read_db()?;
        let mut items = Vec::new();
        let mut after = cursor.clone();
        let mut more = false;
        let mut last = None;
        'pages: loop {
            let sql = format!(
                "SELECT i.record,lower(i.title) FROM items i {grants} WHERE {scope} AND EXISTS(SELECT 1 FROM captures c, json_each(c.record,'$.representations') r WHERE c.item_id=i.id AND {saved}) AND (?7 IS NULL OR (lower(i.title),i.id)>(?7,?8)) ORDER BY lower(i.title),i.id LIMIT 101"
            );
            let mut statement = db.prepare(&sql).map_err(storage)?;
            let rows = statement
                .query_map(
                    params![
                        user.to_string(),
                        query.collection_id.map(|id| id.to_string()),
                        query.search,
                        codec,
                        bitrate,
                        requested,
                        after.as_ref().map(|v| v.0.clone()),
                        after.as_ref().map(|v| v.1.clone()),
                        query.item_id.map(|id| id.to_string()),
                    ],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                )
                .map_err(storage)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(storage)?;
            let exhausted = rows.len() < 101;
            for (raw, key) in rows.into_iter().take(100) {
                let mut item: Item = serde_json::from_str(&raw).map_err(storage)?;
                // SQLite's lower() folds only ASCII, so the cursor keeps its key.
                let position = (key, item.id.to_string());
                after = Some(position.clone());
                crate::hydrate_captures(&db, &mut item)?;
                let mut made_here = db
                    .prepare_cached("SELECT EXISTS(SELECT 1 FROM conversion_recipes WHERE id=?)")
                    .map_err(storage)?;
                let formats = collector_app::saved_formats_of(&item.captures, &mut |id| {
                    made_here
                        .query_row([id.to_string()], |row| row.get(0))
                        .map_err(storage)
                })?;
                let album_tracks: i64 = db
                    .query_row(
                        "SELECT count(*) FROM music_search WHERE item_id=?",
                        [item.id.to_string()],
                        |row| row.get(0),
                    )
                    .map_err(storage)?;
                let album_tracks = album_tracks.max(0) as u32;
                if query.partial_only
                    && !formats
                        .iter()
                        .any(|f| album_tracks > 0 && f.tracks < album_tracks)
                {
                    continue;
                }
                if query.several_opus
                    && formats
                        .iter()
                        .filter(|f| matches!(f.profile, ConversionProfile::Opus { .. }))
                        .count()
                        < 2
                {
                    continue;
                }
                if items.len() == limit {
                    more = true;
                    break 'pages;
                }
                let artwork = db
                    .query_row(
                        "SELECT record FROM library_entry_basics WHERE item_id=?",
                        [item.id.to_string()],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()
                    .map_err(storage)?
                    .and_then(|raw| serde_json::from_str::<collector_app::LibraryEntry>(&raw).ok())
                    .and_then(|entry| entry.artwork);
                last = Some(position);
                items.push(collector_app::SavedFormatAlbum {
                    item_id: item.id,
                    collection_id: item.collection_id,
                    title: item.title.clone(),
                    subtitle: item.subtitle.clone(),
                    artwork,
                    album_tracks,
                    formats,
                });
            }
            if exhausted {
                break;
            }
        }
        let next_cursor = if more {
            last.map(|position: (String, String)| {
                serde_json::to_vec(&position)
                    .map(hex::encode)
                    .map_err(storage)
            })
            .transpose()?
        } else {
            None
        };
        let sql = format!(
            "SELECT json_extract(r.value,'$.profile'),count(DISTINCT i.id),COALESCE(sum((SELECT sum(json_extract(f.value,'$.bytes')) FROM json_each(r.value,'$.files') f)),0) FROM items i {grants} JOIN captures c ON c.item_id=i.id, json_each(c.record,'$.representations') r WHERE {scope} AND {saved} GROUP BY 1 ORDER BY 1"
        );
        let mut statement = db.prepare(&sql).map_err(storage)?;
        let totals = statement
            .query_map(
                params![
                    user.to_string(),
                    query.collection_id.map(|id| id.to_string()),
                    query.search,
                    codec,
                    bitrate,
                    requested,
                    // ?7 and ?8 are the page cursor, unused for totals.
                    None::<String>,
                    None::<String>,
                    query.item_id.map(|id| id.to_string()),
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?
            .into_iter()
            .map(|(profile, albums, bytes)| {
                Ok(collector_app::SavedFormatTotal {
                    profile: serde_json::from_str(&profile).map_err(storage)?,
                    albums: albums.max(0) as u64,
                    bytes: bytes.max(0) as u64,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(collector_app::SavedFormatsPage {
            items,
            next_cursor,
            totals,
        })
    }

    fn metadata_coverage_summary(
        &self,
        user: UserId,
        collection_id: CollectionId,
    ) -> Result<collector_app::MetadataCoverageSummary> {
        let db = self.read_db()?;
        let sql = format!(
            "SELECT
                COUNT(*),
                COALESCE(SUM(CASE WHEN {MUSICBRAINZ_ADOPTED_SQL} THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN {MUSICBRAINZ_ADOPTED_SQL} AND NOT {MUSICBRAINZ_DETAILS_FETCHED_SQL} THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN {DISCOGS_LINKED_SQL} AND NOT {DISCOGS_FETCHED_SQL} THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN {DISCOGS_FETCHED_SQL} THEN 1 ELSE 0 END), 0)
            FROM metadata_health h
            JOIN items i ON i.id=h.item_id
            JOIN private.grants g ON g.collection_id=h.collection_id AND g.user_id=?1 AND g.role>=1
            JOIN private.users u ON u.id=g.user_id AND u.enabled=1
            WHERE i.collection_id=?2 AND i.deleted=0"
        );
        let (total, matched, missing_details, discogs_link_pending, discogs_fetched): (
            u32,
            u32,
            u32,
            u32,
            u32,
        ) = db
            .query_row(
                &sql,
                params![user.to_string(), collection_id.to_string()],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .map_err(storage)?;
        Ok(collector_app::MetadataCoverageSummary {
            total,
            matched_musicbrainz: matched,
            missing_details,
            unmatched: total.saturating_sub(matched),
            discogs_link_pending,
            discogs_fetched,
            discogs_configured: false,
        })
    }

    fn metadata_care_entries(
        &self,
        user: UserId,
        query: &MetadataCareQuery,
        namespace: &str,
        full_language: &str,
    ) -> Result<Page<collector_app::MetadataCareRow>> {
        let limit = query.limit.unwrap_or(50);
        if !(1..=200).contains(&limit) {
            return Err(Error::Invalid(
                "metadata query page must be 1–200 entries".into(),
            ));
        }
        let language = self
            .metadata_preferences(user)?
            .language
            .as_str()
            .split('-')
            .next()
            .unwrap_or("en")
            .to_ascii_lowercase();
        let scope = Digest::sha256(
            &serde_json::to_vec(&(
                user,
                &language,
                namespace,
                query.collection_id,
                &query.search,
                query.reason,
                query.needs_attention,
                query.level,
                &query.setup_system,
                query.intake_id,
                query.include_polish,
                &query.module,
                query.item_id,
                query.metadata_status,
            ))
            .map_err(storage)?,
        )
        .hex;
        let cursor = if let Some(raw) = &query.cursor {
            if raw.len() > 32768 {
                return Err(Error::Invalid("metadata cursor is too large".into()));
            }
            let (saved, title, id): (String, String, String) = serde_json::from_slice(
                &hex::decode(raw).map_err(|_| Error::Invalid("invalid metadata cursor".into()))?,
            )
            .map_err(|_| Error::Invalid("invalid metadata cursor".into()))?;
            if saved != scope || id.parse::<ItemId>().is_err() {
                return Err(Error::Conflict);
            }
            Some((title, id))
        } else {
            None
        };
        let order = review_order(query);
        let filter = review_filter(query, 12, 13, 14);
        let db = self.read_db()?;
        let tx = db.unchecked_transaction().map_err(storage)?;
        let sql = format!(
            "SELECT COALESCE(c.record,json_set(b.record,'$.title',COALESCE(d.title,i.title),'$.subtitle',COALESCE(d.subtitle,i.subtitle))),{order},g.role,(SELECT json_object('id',j.id,'state',j.state,'phase',j.phase) FROM private.jobs j WHERE j.user_id=?1 AND j.item_id=i.id AND j.kind='digital_album_matching' ORDER BY j.created_at DESC,j.id DESC LIMIT 1),h.reasons,h.details,{MUSICBRAINZ_ADOPTED_SQL},{MUSICBRAINZ_DETAILS_FETCHED_SQL},{MUSICBRAINZ_UPDATED_AT_SQL},{DISCOGS_LINKED_SQL},{DISCOGS_FETCHED_SQL} FROM metadata_health h JOIN items i ON i.id=h.item_id LEFT JOIN metadata_language_display d ON d.item_id=i.id AND d.language=?9 JOIN private.grants g ON g.collection_id=h.collection_id AND g.user_id=?1 AND g.role>=1 JOIN private.users u ON u.id=g.user_id AND u.enabled=1 JOIN library_entry_basics b ON b.item_id=i.id LEFT JOIN library_entry_versions v ON v.item_id=i.id LEFT JOIN library_entries c ON c.item_id=i.id AND c.token=v.token AND c.namespace=?10 AND c.language=?11 AND c.role=g.role WHERE i.deleted=0 AND {filter} AND (?4='' OR instr(lower(COALESCE(d.title,i.title)||' '||COALESCE(d.subtitle,i.subtitle)),lower(?4))>0) AND (?5=0 OR ({order},i.id)>(?6,?7)) ORDER BY {order},i.id LIMIT ?8"
        );
        let mut stmt = tx.prepare(&sql).map_err(storage)?;
        let mut rows = stmt
            .query(params![
                user.to_string(),
                query.collection_id.map(|id| id.to_string()),
                query.needs_attention,
                query.search,
                cursor.is_some(),
                cursor.as_ref().map(|value| value.0.as_str()).unwrap_or(""),
                cursor.as_ref().map(|value| value.1.as_str()).unwrap_or(""),
                u32::from(limit) + 1,
                language,
                namespace,
                full_language,
                query.setup_system,
                query.intake_id.map(|id| id.to_string()),
                query.module.as_ref().map(|module| module.0.as_str())
            ])
            .map_err(storage)?;
        let mut items = Vec::new();
        let mut encoded = 0;
        let mut last = None;
        let mut more = false;
        while let Some(row) = rows.next().map_err(storage)? {
            if items.len() == usize::from(limit) {
                more = true;
                break;
            }
            let item: collector_app::LibraryEntry =
                serde_json::from_str(&row.get::<_, String>(0).map_err(storage)?)
                    .map_err(storage)?;
            let matching: Option<String> = row.get(3).map_err(storage)?;
            let reasons = entry_reasons(
                &tx,
                user,
                item.id,
                &item.module.0,
                &row.get::<_, String>(4).map_err(storage)?,
                row.get::<_, Option<String>>(5).map_err(storage)?.as_deref(),
            )?;
            let mb_matched: bool = row.get(6).map_err(storage)?;
            let mb_details: bool = row.get(7).map_err(storage)?;
            let mb_updated_raw: Option<String> = row.get(8).map_err(storage)?;
            let has_discogs_link: bool = row.get(9).map_err(storage)?;
            let has_discogs_credits: bool = row.get(10).map_err(storage)?;
            let entry = collector_app::MetadataCareEntry {
                reasons,
                id: item.id,
                collection_id: item.collection_id,
                title: item.title,
                subtitle: item.subtitle,
                module: item.module,
                artwork: item.artwork,
                summary_state: item.summary_state,
                metadata_provisional: item.metadata_provisional,
                metadata_tentative: item.metadata_tentative,
                matching: matching
                    .map(|v| serde_json::from_str(&v).map_err(storage))
                    .transpose()?,
                musicbrainz_matched: mb_matched,
                musicbrainz_details_fetched: mb_details,
                musicbrainz_updated_at: mb_updated_raw
                    .as_deref()
                    .and_then(|raw| chrono::DateTime::parse_from_rfc3339(raw).ok())
                    .map(|dt| dt.with_timezone(&chrono::Utc)),
                has_discogs_link,
                has_discogs_credits,
            };
            let size = serde_json::to_vec(&entry).map_err(storage)?.len();
            if encoded + size > 96 * 1024 {
                if items.is_empty() {
                    return Err(Error::Invalid("metadata row exceeds page budget".into()));
                }
                more = true;
                break;
            }
            encoded += size;
            last = Some((
                scope.clone(),
                row.get::<_, String>(1).map_err(storage)?,
                item.id.to_string(),
            ));
            items.push(collector_app::MetadataCareRow {
                entry,
                role: role_from_database(row.get(2).map_err(storage)?)?,
            });
        }
        let next_cursor = if more {
            last.map(|value| serde_json::to_vec(&value).map(hex::encode).map_err(storage))
                .transpose()?
        } else {
            None
        };
        Ok(Page { items, next_cursor })
    }

    fn album_group_proposals(
        &self,
        user: UserId,
        item: ItemId,
        after: Option<ItemId>,
        page_limit: u16,
    ) -> Result<Page<Item>> {
        if !(1..=200).contains(&page_limit) {
            return Err(Error::Invalid("Use a 1–200 proposal page.".into()));
        }
        let db = self.read_db()?;
        let mut stmt=db.prepare("SELECT DISTINCT i.id,i.record FROM album_group_members own JOIN album_group_members peer ON peer.collection_id=own.collection_id AND peer.album_id=own.album_id AND peer.item_id<>own.item_id JOIN items i ON i.id=peer.item_id JOIN private.grants g ON g.user_id=?1 AND g.collection_id=i.collection_id AND g.role>=1 WHERE own.item_id=?2 AND i.deleted=0 AND NOT EXISTS(SELECT 1 FROM album_group_separations s WHERE s.item_id=own.item_id AND s.peer_id=peer.item_id) AND (?3 IS NULL OR i.id>?3) ORDER BY i.id LIMIT ?4").map_err(storage)?;
        let mut items = stmt
            .query_map(
                params![
                    user.to_string(),
                    item.to_string(),
                    after.map(|v| v.to_string()),
                    u32::from(page_limit) + 1
                ],
                |r| r.get::<_, String>(1),
            )
            .map_err(storage)?
            .map(|raw| serde_json::from_str::<Item>(&raw.map_err(storage)?).map_err(storage))
            .collect::<Result<Vec<_>>>()?;
        let next_cursor = if items.len() > usize::from(page_limit) {
            items.pop();
            items.last().map(|item| item.id.to_string())
        } else {
            None
        };
        Ok(Page { items, next_cursor })
    }
    fn preparation_care_rows(
        &self,
        user: UserId,
        query: &MetadataCareQuery,
        profile: &ConversionProfile,
        namespace: &str,
        language: &str,
    ) -> Result<collector_app::PreparationCarePage> {
        let page_limit = query.limit.unwrap_or(50);
        if !(1..=200).contains(&page_limit) || query.search.len() > 256 {
            return Err(Error::Invalid(
                "Use a 1–200 entry page and a search of at most 256 characters.".into(),
            ));
        }
        let display_language = language
            .split('-')
            .next()
            .unwrap_or("en")
            .to_ascii_lowercase();
        let profile_index = ConversionProfile::PRESETS
            .iter()
            .position(|p| p == profile)
            .ok_or_else(|| Error::Invalid("Unsupported audio preparation profile".into()))?;
        let path = format!("$.preparation[{profile_index}]");
        let db = self.read_db()?;
        let snapshot = db.unchecked_transaction().map_err(storage)?;
        let revision = crate::library::revision(&snapshot)?;
        let scope = Digest::sha256(
            &serde_json::to_vec(&(
                user,
                query.collection_id,
                &query.search,
                query.needs_attention,
                "preparation",
                language,
                profile,
                &revision,
            ))
            .map_err(storage)?,
        )
        .hex;
        let cursor = if let Some(raw) = &query.cursor {
            if raw.len() > 32768 {
                return Err(Error::Invalid("preparation cursor too large".into()));
            }
            let (saved, title, id): (String, String, String) =
                serde_json::from_slice(&hex::decode(raw).map_err(storage)?).map_err(storage)?;
            if saved != scope {
                return Err(Error::Conflict);
            }
            Some((title, id))
        } else {
            None
        };

        let from = PREPARATION_ROWS;
        let collection = query.collection_id.map(|id| id.to_string());
        let user = user.to_string();
        let common = rusqlite::named_params! {":display":display_language,":user":user,":namespace":namespace,":language":language,":collection":collection,":search":query.search};
        let state: i64 = snapshot.query_row(&format!("SELECT COALESCE(MAX(CASE WHEN c.item_id IS NOT NULL THEN 0 WHEN a.item_id IS NULL THEN 2 ELSE 1 END),0) {from}"), common, |row| row.get(0)).map_err(storage)?;
        let mut stmt = snapshot.prepare(&format!("SELECT COALESCE(json_remove(c.record,'$.preparation'),json_set(basic.record,'$.title',COALESCE(d.title,i.title),'$.subtitle',COALESCE(d.subtitle,i.subtitle))),
            COALESCE(d.title_key,i.title_key), i.revision, json_extract(c.record,:profile), a.item_id IS NOT NULL
            {from} AND (:attention=0 OR json_extract(c.record,:profile||'.needs_attention')=1)
            AND (:after=0 OR (COALESCE(d.title_key,i.title_key),i.id)>(:title,:id))
            ORDER BY COALESCE(d.title_key,i.title_key),i.id LIMIT :limit")).map_err(storage)?;
        let mut parameters = common.to_vec();
        let after = cursor.is_some();
        let title = cursor.as_ref().map(|v| v.0.as_str()).unwrap_or("");
        let id = cursor.as_ref().map(|v| v.1.as_str()).unwrap_or("");
        let limit = u32::from(page_limit) + 1;
        parameters.extend(rusqlite::named_params! {":profile":path,":attention":query.needs_attention,":after":after,":title":title,":id":id,":limit":limit});
        let mut rows = stmt.query(parameters.as_slice()).map_err(storage)?;
        let mut items = Vec::new();
        let mut last = None;
        while let Some(row) = rows.next().map_err(storage)? {
            if items.len() == usize::from(page_limit) {
                return Ok(collector_app::PreparationCarePage {
                    items,
                    next_cursor: last
                        .map(|v| serde_json::to_vec(&v).map(hex::encode).map_err(storage))
                        .transpose()?,
                    catalog_revision: revision,
                    summary_state: preparation_summary_state(state),
                });
            }
            let mut item: LibraryEntry =
                serde_json::from_str(&row.get::<_, String>(0).map_err(storage)?)
                    .map_err(storage)?;
            if item.summary_state == collector_app::LibrarySummaryState::Pending
                && row.get::<_, bool>(4).map_err(storage)?
            {
                item.summary_state = collector_app::LibrarySummaryState::Retrying;
            }
            last = Some((&scope, row.get::<_, String>(1).map_err(storage)?, item.id));
            items.push(collector_app::PreparationCareEntry {
                item,
                revision: Revision(row.get(2).map_err(storage)?),
                readiness: row
                    .get::<_, Option<String>>(3)
                    .map_err(storage)?
                    .map(|raw| serde_json::from_str(&raw).map_err(storage))
                    .transpose()?,
            });
        }
        Ok(collector_app::PreparationCarePage {
            items,
            next_cursor: None,
            catalog_revision: revision,
            summary_state: preparation_summary_state(state),
        })
    }
    fn preparation_batch_selection(
        &self,
        user: UserId,
        selection: &collector_app::LibrarySelection,
        profile: &ConversionProfile,
        namespace: &str,
        language: &str,
    ) -> Result<Vec<collector_app::PreparationBatchEntry>> {
        let (query, explicit, exclusions) = match selection {
            collector_app::LibrarySelection::Explicit { items } => (None, Some(items), &[][..]),
            collector_app::LibrarySelection::AllMatching { query, exclusions } => {
                (Some(query), None, exclusions.as_slice())
            }
        };
        let display = language
            .split('-')
            .next()
            .unwrap_or("en")
            .to_ascii_lowercase();
        let profile_index = ConversionProfile::PRESETS
            .iter()
            .position(|p| p == profile)
            .ok_or_else(|| Error::Invalid("Unsupported audio preparation profile".into()))?;
        let path = format!("$.preparation[{profile_index}].needs_attention");
        let db = self.read_db()?;
        let snapshot = db.unchecked_transaction().map_err(storage)?;
        let scope = format!(
            "{PREPARATION_ROWS}
            AND i.id NOT IN (SELECT value FROM json_each(:exclusions))"
        );
        let collection = query.and_then(|q| q.collection_id).map(|id| id.to_string());
        let user = user.to_string();
        let exclusions = serde_json::to_string(exclusions).map_err(storage)?;
        let common = rusqlite::named_params! {
            ":display":display,":user":user,":namespace":namespace,":language":language,
            ":collection":collection,":search":query.map_or("", |q| q.search.as_str()),":exclusions":exclusions
        };
        let attention = query.is_some_and(|q| q.needs_attention);
        if attention
            && snapshot
                .query_row(
                    &format!("SELECT EXISTS(SELECT 1 {scope} AND c.item_id IS NULL)"),
                    common,
                    |row| row.get::<_, bool>(0),
                )
                .map_err(storage)?
        {
            // The summary worker rebuilds stale rows within moments; callers
            // treat this like a briefly busy catalog and try again.
            return Err(Error::CatalogBusy);
        }

        // Use the ID index for explicit selection and freeze all matching IDs
        // from a single read snapshot instead of re-running readiness per page.
        let explicit_sql = if explicit.is_some() {
            "AND i.id IN (SELECT value FROM json_each(:items))"
        } else {
            ""
        };
        let mut stmt = snapshot.prepare(&format!(
            "SELECT i.id,i.collection_id,i.revision,COALESCE(d.title,i.title),
                    COALESCE(json_extract(c.record,'$.artwork.id'),json_extract(basic.record,'$.artwork.id'))
             {scope} {explicit_sql} AND (:attention=0 OR json_extract(c.record,:profile)=1)
             ORDER BY i.id LIMIT 10001"
        )).map_err(storage)?;
        let mut parameters = common.to_vec();
        parameters.extend(rusqlite::named_params! {":attention":attention,":profile":path});
        let ids = explicit
            .map(serde_json::to_string)
            .transpose()
            .map_err(storage)?;
        if let Some(ids) = &ids {
            parameters.push((":items", ids));
        }
        let mut rows = stmt.query(parameters.as_slice()).map_err(storage)?;
        let mut entries = Vec::new();
        while let Some(row) = rows.next().map_err(storage)? {
            entries.push(collector_app::PreparationBatchEntry {
                item_id: row
                    .get::<_, String>(0)
                    .map_err(storage)?
                    .parse()
                    .map_err(storage)?,
                collection_id: row
                    .get::<_, String>(1)
                    .map_err(storage)?
                    .parse()
                    .map_err(storage)?,
                revision: Revision(row.get(2).map_err(storage)?),
                title: row.get(3).map_err(storage)?,
                artwork_asset_id: row
                    .get::<_, Option<String>>(4)
                    .map_err(storage)?
                    .map(|value| value.parse().map_err(storage))
                    .transpose()?,
            });
        }
        if explicit.is_some_and(|items| items.len() != entries.len()) {
            return Err(Error::Forbidden);
        }
        Ok(entries)
    }
    fn metadata_preferences(&self, user: UserId) -> Result<MetadataPreferences> {
        let db = self.read_db()?;
        let exists: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM private.users WHERE id=? AND enabled=1)",
                [user.to_string()],
                |row| row.get(0),
            )
            .map_err(storage)?;
        if !exists {
            return Err(Error::Unauthenticated);
        }
        let value: Option<(u64, String)> = db
            .query_row(
                "SELECT revision,language FROM private.metadata_preferences WHERE user_id=?",
                [user.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(storage)?;
        let (revision, language) = value.unwrap_or((0, "en".into()));
        Ok(MetadataPreferences {
            revision: Revision(revision),
            language: LanguageTag::new(language)?,
        })
    }
    fn save_metadata_preferences(
        &self,
        user: UserId,
        command: &UpdateMetadataPreferences,
    ) -> Result<MetadataPreferences> {
        let mut db = lock(&self.db)?;
        let tx = db.transaction().map_err(storage)?;
        let revision: u64 = tx
            .query_row(
                "SELECT revision FROM private.metadata_preferences WHERE user_id=?",
                [user.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?
            .unwrap_or(0);
        if Revision(revision) != command.expected_revision {
            return Err(Error::Conflict);
        }
        let result = MetadataPreferences {
            revision: Revision(revision.checked_add(1).ok_or(Error::Conflict)?),
            language: LanguageTag::new(command.language.as_str())?,
        };
        tx.execute("INSERT INTO private.metadata_preferences VALUES(?,?,?) ON CONFLICT(user_id) DO UPDATE SET revision=excluded.revision,language=excluded.language",params![user.to_string(),result.revision.0,result.language.as_str()]).map_err(storage)?;
        self.record_command(&tx, &result)?;
        tx.commit().map_err(storage)?;
        Ok(result)
    }
}

/// SQL condition for one reason filter. Reason keys are fixed identifiers, so
/// formatting them into SQL is safe.
fn reason_filter(reason: Option<collector_app::MetadataReviewReason>) -> String {
    use collector_app::review_reasons as R;
    match reason {
        None => "1".into(),
        Some(R::LOOKUP_FAILED) => FAILED_LOOKUP.into(),
        Some(R::GROUPING_PROPOSAL) => GROUPING_PROPOSAL.into(),
        // Each import row carries one reason (see live_reasons); the import
        // list's own filter reads the same conditions.
        Some(reason @ (R::UPLOAD_INTERRUPTED | R::IMPORT_WAITING | R::IMPORT_FAILED)) => {
            import_rows(
                &crate::provisional_imports::import_reason_condition(reason)
                    .expect("an import reason"),
            )
        }
        Some(R::WORK_FAILED) => WORK_FAILED.into(),
        Some(R::INTEGRITY_MISMATCH) => INTEGRITY_MISMATCH.into(),
        // Worked out once the tracks are read: saved for the entry's
        // current version only.
        Some(reason) if collector_app::review_states::derived_reasons().contains(&reason) => {
            // Disc numbers are also worked out when the entry is saved.
            format!(
                "(instr(h.reasons,'\"{key}\"')>0 OR (({DERIVED_CURRENT} AND instr(h.derived_reasons,'\"{key}\"')>0) AND NOT {working})))",
                key = reason.key(),
                working = import_working()
            )
        }
        Some(reason) => format!("instr(h.reasons,'\"{}\"')>0", reason.key()),
    }
}

/// How long a finished import's entry stays under "Done recently".
const DONE_RECENTLY_SECONDS: i64 = 14 * 24 * 60 * 60;

/// The entry finished an import within the "Done recently" window (the
/// cutoff is parameter 4) and no import of it is still working.
fn done_recently_condition() -> String {
    format!(
        "(EXISTS(SELECT 1 FROM private.guided_ingest_intents gd JOIN private.imports imports ON imports.id=gd.import_id WHERE gd.target_item_id=i.id AND gd.user_id=?1 AND gd.cancelled=0 AND gd.updated_at>=?4 AND {} AND {IMPORT_SHOWN}) AND NOT {})",
        crate::provisional_imports::import_status_condition("added"),
        import_working()
    )
}

/// Which entries a Review list shows by level: Needs you, with or without
/// nice-to-haves. Filtering by one game catalog's wait also shows the entries
/// waiting for it, since that wait is what the filter asks about.
fn review_attention(query: &MetadataCareQuery) -> String {
    let needs_you = needs_you_condition();
    let attention = if query.include_polish {
        format!("({needs_you} OR (h.polish=1 AND NOT {}))", import_working())
    } else {
        needs_you
    };
    if query.setup_system.is_some() {
        format!("({attention} OR h.setup=1)")
    } else {
        attention
    }
}

/// The WHERE conditions a Review list query and its count share apart from
/// the level: collection, reason, level filter, catalog wait, batch and
/// collection type. `system`, `intake` and `module` are the positions of
/// those parameters.
fn review_scope(query: &MetadataCareQuery, system: usize, intake: usize, module: usize) -> String {
    let reason = reason_filter(query.reason);
    let level = match query.level {
        Some(collector_app::ReviewLevel::Polish) => "h.polish=1",
        Some(collector_app::ReviewLevel::Setup) => "h.setup=1",
        _ => "1",
    };
    let member = INTAKE_MEMBER.replace("{intake}", &intake.to_string());
    format!(
        "(?2 IS NULL OR h.collection_id=?2) AND ({reason}) AND ({level}) AND (?{system} IS NULL OR h.setup_system=?{system}) AND (?{intake} IS NULL OR {member}) AND (?{module} IS NULL OR EXISTS(SELECT 1 FROM collections ct WHERE ct.id=h.collection_id AND json_extract(ct.record,'$.binding.module')=?{module}))"
    )
}

/// The WHERE conditions a Review list query shares: `review_scope`, and the
/// level (parameter 3 says whether to apply it).
fn review_filter(query: &MetadataCareQuery, system: usize, intake: usize, module: usize) -> String {
    // An ItemId is a parsed UUID, so writing it into the SQL is safe.
    let item = query
        .item_id
        .map(|id| format!(" AND i.id='{id}'"))
        .unwrap_or_default();
    let status = match query.metadata_status {
        None | Some(collector_app::MetadataFreshnessFilter::All) => String::new(),
        Some(collector_app::MetadataFreshnessFilter::MatchedMusicBrainz) => {
            format!(" AND {MUSICBRAINZ_ADOPTED_SQL}")
        }
        Some(collector_app::MetadataFreshnessFilter::MissingDetails) => {
            format!(" AND {MUSICBRAINZ_ADOPTED_SQL} AND NOT {MUSICBRAINZ_DETAILS_FETCHED_SQL}")
        }
        Some(collector_app::MetadataFreshnessFilter::Unmatched) => {
            format!(" AND NOT {MUSICBRAINZ_ADOPTED_SQL}")
        }
        Some(collector_app::MetadataFreshnessFilter::HasDiscogsLinkNotFetched) => {
            format!(" AND {DISCOGS_LINKED_SQL} AND NOT {DISCOGS_FETCHED_SQL}")
        }
        Some(collector_app::MetadataFreshnessFilter::HasDiscogsCredits) => {
            format!(" AND {DISCOGS_FETCHED_SQL}")
        }
    };
    format!(
        "{} AND (?3=0 OR {}){item}{status}",
        review_scope(query, system, intake, module),
        review_attention(query)
    )
}

/// What an import step is called in a sentence. Type-specific work is named
/// by the type.
fn work_name(module: &str, kind: &str) -> Option<String> {
    let shared = match kind {
        "import_staging" => Some("Copying the files"),
        "import_analysis" => Some("Reading the files"),
        "import_publication" => Some("Saving the files"),
        "metadata_resolution" => Some("Looking up metadata"),
        _ => None,
    };
    shared
        .or_else(|| collector_app::review_work_name(module, kind))
        .map(String::from)
}

/// Whether running a step again can change its outcome: copying and outside
/// lookups can; reading the same saved bytes again can't.
fn retry_can_help(kind: &str) -> bool {
    !matches!(kind, "import_analysis")
}

fn raw_detail(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(1000)
        .collect::<String>()
}

/// Every open reason of one entry: those saved with the entry (with their
/// recorded facts) and those read now from imports, jobs, album proposals,
/// integrity checks and the built library summary. Reads catalog and private
/// rows only.
pub(crate) fn entry_reasons(
    db: &Connection,
    user: UserId,
    item: ItemId,
    module: &str,
    stored: &str,
    details: Option<&str>,
) -> Result<Vec<collector_app::ReviewReasonView>> {
    use collector_app::{MetadataReviewReason as Reason, StoredReasonFacts};
    let stored: Vec<Reason> = serde_json::from_str(stored).map_err(storage)?;
    let details: std::collections::BTreeMap<String, StoredReasonFacts> = details
        .map(serde_json::from_str)
        .transpose()
        .map_err(storage)?
        .unwrap_or_default();
    let mut found = stored
        .into_iter()
        .map(|reason| {
            (
                reason,
                details
                    .get(reason.key())
                    .map(StoredReasonFacts::facts)
                    .unwrap_or_default(),
            )
        })
        .collect::<Vec<_>>();
    found.extend(live_reasons(db, user, item, module)?);
    Ok(collector_app::review_reason_views(module, found))
}

/// The imports of entry `?2`: those aimed at it by their guided intent and
/// those attached to it. Each side is read through its own index, and the
/// joined order (`CROSS JOIN`) keeps SQLite from scanning all of the
/// person's imports instead.
const ENTRY_IMPORTS: &str = "(SELECT import_id AS id FROM private.guided_ingest_intents WHERE target_item_id=?2 UNION SELECT id FROM private.imports WHERE item_id=?2) entry_imports CROSS JOIN private.imports imports ON imports.id=entry_imports.id";

/// Reasons worked out when read: a failed lookup, a grouping proposal,
/// imports that stopped, wait or lost their upload, other failed work, a
/// failed integrity check, blocked album playback and an AccurateRip
/// mismatch. Nothing is reported for an entry whose import still works
/// except that import's own state.
pub(crate) fn live_reasons(
    db: &Connection,
    user: UserId,
    item: ItemId,
    module: &str,
) -> Result<
    Vec<(
        collector_app::MetadataReviewReason,
        collector_app::ReviewReasonFacts,
    )>,
> {
    use collector_app::{ReviewReasonFacts, review_reasons as R};
    let ids = params![user.to_string(), item.to_string()];
    let mut found = Vec::new();
    let lookup: Option<(String, String, Option<String>, bool)> = db
        .query_row(
            "SELECT j.id,j.state,j.error,(json_extract(j.request,'$.import_id') IS NULL AND COALESCE(json_extract(j.request,'$.dismissed'),0)=0 AND (json_extract(j.request,'$.bulk_parent') IS NULL OR EXISTS(SELECT 1 FROM private.bulk_library b WHERE b.id=json_extract(j.request,'$.bulk_parent') AND b.state IN ('accepted','completed')))) FROM private.jobs j WHERE j.item_id=?2 AND j.user_id=?1 AND j.kind='metadata_resolution' ORDER BY j.created_at DESC,j.id DESC LIMIT 1",
            ids,
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .map_err(storage)?;
    if let Some((id, state, error, active)) = lookup
        && state == "failed"
        && active
    {
        found.push((
            R::LOOKUP_FAILED,
            ReviewReasonFacts {
                detail: error.as_deref().map(raw_detail),
                job_id: Some(id.parse().map_err(storage)?),
                retryable: true,
                ..Default::default()
            },
        ));
    }
    let grouping: bool = db
        .prepare_cached(&format!(
            "SELECT {GROUPING_PROPOSAL} FROM items i WHERE i.id=?1"
        ))
        .map_err(storage)?
        .query_row([item.to_string()], |row| row.get(0))
        .optional()
        .map_err(storage)?
        .unwrap_or(false);
    if grouping {
        found.push((R::GROUPING_PROPOSAL, ReviewReasonFacts::default()));
    }
    // Every import of the entry that needs the user, each its own reason.
    let imports_of_entry: i64 = db
        .query_row(
            &format!("SELECT count(DISTINCT imports.id) FROM {ENTRY_IMPORTS} LEFT JOIN private.guided_ingest_intents g ON g.import_id=imports.id WHERE imports.user_id=?1 AND imports.phase<>'cancelled' AND COALESCE(g.cancelled,0)=0"),
            ids,
            |row| row.get(0),
        )
        .map_err(storage)?;
    let mut statement = db
        .prepare_cached(&format!(
            "SELECT imports.id,imports.package_name,imports.phase,g.enrichment_error,g.preparation_error,g.cd_check_error,{needs},{waiting},{interrupted},(SELECT j.kind FROM private.jobs j WHERE j.user_id=imports.user_id AND json_extract(j.request,'$.import_id')=imports.id AND j.kind<>'inbox_cleanup' AND j.state='failed' ORDER BY j.created_at DESC,j.id DESC LIMIT 1),(SELECT j.error FROM private.jobs j WHERE j.user_id=imports.user_id AND json_extract(j.request,'$.import_id')=imports.id AND j.kind<>'inbox_cleanup' AND j.state='failed' ORDER BY j.created_at DESC,j.id DESC LIMIT 1),(SELECT j.id FROM private.jobs j WHERE j.user_id=imports.user_id AND json_extract(j.request,'$.import_id')=imports.id AND j.state='failed' ORDER BY j.created_at DESC,j.id DESC LIMIT 1) FROM {ENTRY_IMPORTS} LEFT JOIN private.guided_ingest_intents g ON g.import_id=imports.id WHERE imports.user_id=?1 AND imports.phase<>'cancelled' AND COALESCE(g.cancelled,0)=0 AND {IMPORT_SHOWN} ORDER BY imports.created_at,imports.id LIMIT 64",
            needs = crate::provisional_imports::IMPORT_NEEDS_YOU,
            waiting = crate::provisional_imports::IMPORT_WAITING_ROW,
            interrupted = crate::provisional_imports::UPLOAD_INTERRUPTED_ROW,
        ))
        .map_err(storage)?;
    type ImportRow = (
        String,
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        bool,
        bool,
        bool,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let rows = statement
        .query_map(ids, |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
                row.get(8)?,
                row.get(9)?,
                row.get(10)?,
                row.get(11)?,
            ))
        })
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<ImportRow>>>()
        .map_err(storage)?;
    for (
        id,
        name,
        phase,
        enrichment,
        preparation,
        cd_check,
        stopped,
        waiting,
        interrupted,
        kind,
        error,
        job,
    ) in rows
    {
        let import_id: ImportId = id.parse().map_err(storage)?;
        let base = ReviewReasonFacts {
            import_id: Some(import_id),
            import_name: Some(name),
            only_import: imports_of_entry <= 1,
            // Say only what is known: published imports saved their files.
            files_saved: (phase == "published").then_some(true),
            ..Default::default()
        };
        // Failure first, as on every screen; then an interrupted upload, then
        // a wait for a choice (`import_reason_condition` reads the same).
        if stopped {
            let (work, cause, detail, retryable) = if let Some(error) = cd_check {
                (
                    Some("Checking the disc".to_string()),
                    Some("the disc could not be checked".to_string()),
                    Some(raw_detail(&error)),
                    true,
                )
            } else if let Some(kind) = &kind {
                // A cover that couldn't be fetched is not a stopped import:
                // the entry's "No cover" reason offers "Add a cover".
                (
                    work_name(module, kind),
                    None,
                    error.as_deref().map(raw_detail),
                    retry_can_help(kind),
                )
            } else if let Some(error) = preparation {
                (
                    Some("Making an extra format".into()),
                    None,
                    Some(raw_detail(&error)),
                    true,
                )
            } else {
                // A coordination failure of the import itself: retrying the
                // same steps gives the same answer.
                (None, None, enrichment.as_deref().map(raw_detail), false)
            };
            found.push((
                R::IMPORT_FAILED,
                ReviewReasonFacts {
                    work,
                    cause,
                    detail,
                    retryable,
                    job_id: job.map(|id| id.parse()).transpose().map_err(storage)?,
                    ..base
                },
            ));
        } else if interrupted {
            found.push((R::UPLOAD_INTERRUPTED, base));
        } else if waiting {
            found.push((R::IMPORT_WAITING, base));
        }
    }
    let work: Option<(String, String, Option<String>)> = db
        .query_row(
            &format!(
                "SELECT j.id,j.kind,j.error FROM items i JOIN private.jobs j ON j.item_id=i.id AND j.user_id=?1 WHERE i.id=?2 AND {} ORDER BY j.created_at DESC,j.id DESC LIMIT 1",
                WORK_FAILED.replacen("EXISTS(SELECT 1 FROM private.jobs j WHERE j.item_id=i.id AND j.user_id=?1 AND ", "(", 1)
            ),
            ids,
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(storage)?;
    if let Some((id, kind, error)) = work {
        found.push((
            R::WORK_FAILED,
            ReviewReasonFacts {
                work: work_name(module, &kind),
                detail: error.as_deref().map(raw_detail),
                job_id: Some(id.parse().map_err(storage)?),
                retryable: true,
                ..Default::default()
            },
        ));
    }
    let integrity: bool = db
        .prepare_cached(&format!(
            "SELECT {INTEGRITY_MISMATCH} FROM items i WHERE i.id=?1"
        ))
        .map_err(storage)?
        .query_row([item.to_string()], |row| row.get(0))
        .optional()
        .map_err(storage)?
        .unwrap_or(false);
    if integrity {
        found.push((R::INTEGRITY_MISMATCH, ReviewReasonFacts::default()));
    }
    let working: bool = db
        .prepare_cached(&format!(
            "SELECT {} FROM items i WHERE i.id=?2 AND ?1 IS NOT NULL",
            import_working()
        ))
        .map_err(storage)?
        .query_row(ids, |row| row.get(0))
        .optional()
        .map_err(storage)?
        .unwrap_or(false);
    if !working {
        // Saved for the entry's current version only.
        let derived: Option<String> = db
            .query_row(
                "SELECT h.derived_reasons FROM metadata_health h JOIN library_entry_versions rv ON rv.item_id=h.item_id AND rv.token=h.derived_token WHERE h.item_id=?1",
                [item.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?;
        if let Some(derived) = derived {
            let saved: Vec<(
                collector_app::MetadataReviewReason,
                collector_app::StoredReasonFacts,
            )> = serde_json::from_str(&derived).map_err(storage)?;
            found.extend(
                saved
                    .into_iter()
                    .map(|(reason, facts)| (reason, facts.facts())),
            );
        }
    }
    Ok(found)
}
/// A saved format with fewer tracks than the album plays. Reads catalog rows
/// only.
pub(crate) fn partial_saved_format(db: &Connection, item: ItemId) -> Result<bool> {
    db.query_row(
        "WITH saved AS (SELECT json_extract(r.value,'$.profile') AS profile,count(*) AS tracks FROM captures c, json_each(c.record,'$.representations') r WHERE c.item_id=?1 AND json_extract(r.value,'$.source') IS NOT NULL AND json_extract(r.value,'$.profile') IS NOT NULL AND EXISTS(SELECT 1 FROM conversion_recipes cr WHERE cr.id=json_extract(r.value,'$.id')) GROUP BY 1) SELECT EXISTS(SELECT 1 FROM saved WHERE tracks<(SELECT count(*) FROM music_search WHERE item_id=?1))",
        [item.to_string()],
        |row| row.get(0),
    )
    .map_err(storage)
}

/// The newest observation of one operation over a representation's current
/// bytes, if any. Catalog rows only.
fn current_observation(
    db: &Connection,
    representation: &Representation,
    operation: &str,
) -> Result<Option<collector_app::PortableProcessingRecord>> {
    crate::processing::latest_representation_observation(db, representation, operation)
}

/// Latest game identification for the entry's current imports, if any.
/// Identifications recorded before extensions named a system get the
/// system the main file's extension names, so stored ".sfc" entries wait
/// for one catalog, not every cartridge system. Names only; nothing is read.
fn current_game_identification(
    db: &Connection,
    item: &Item,
) -> Result<Option<collector_app::GameIdentification>> {
    // Only types that wait on catalogs (a setup reason) identify files.
    let module = item.domain.module.0.as_str();
    if !collector_app::review_reasons_for(module)
        .iter()
        .any(|reason| {
            collector_app::review_reason_level(module, *reason) == collector_app::ReviewLevel::Setup
        })
    {
        return Ok(None);
    }
    for representation in item.captures.iter().flat_map(|c| &c.representations) {
        if let Some(record) = current_observation(db, representation, "org.junk.games.identify")? {
            let mut identification: collector_app::GameIdentification =
                record.observation.typed_result.payload.parse()?;
            if identification.detected_system.is_none() {
                let systems = representation
                    .files
                    .iter()
                    .filter_map(|file| collector_app::extension_system(&file.name))
                    .collect::<std::collections::BTreeSet<_>>();
                if systems.len() == 1 {
                    identification.detected_system = systems.into_iter().next();
                }
            }
            return Ok(Some(identification));
        }
    }
    Ok(None)
}

/// The recorded file tracks of each of the entry's analysed digital imports.
fn current_file_manifests(
    db: &Connection,
    item: &Item,
) -> Result<std::collections::BTreeMap<RepresentationId, collector_app::FileTrackManifest>> {
    let mut manifests = std::collections::BTreeMap::new();
    for representation in item
        .captures
        .iter()
        .flat_map(|c| &c.representations)
        .filter(|representation| representation.source.is_none())
    {
        if let Some(record) =
            current_observation(db, representation, "org.junk.music.import-analysis")?
            && let Ok(output) = record
                .observation
                .typed_result
                .payload
                .parse::<collector_app::MusicImportAnalysisOutput>()
            && let Some(manifest) = output.file_tracks
        {
            manifests.insert(representation.id, manifest);
        }
    }
    Ok(manifests)
}

pub(crate) fn project_health(db: &Connection, item: &Item) -> Result<()> {
    let authority: Option<String> = db
        .query_row(
            "SELECT record FROM metadata_authorities WHERE id=?",
            [item.id.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?;
    let record = authority
        .map(|raw| {
            serde_json::from_str::<collector_app::MetadataAuthorityRecord>(&raw).map_err(storage)
        })
        .transpose()?;
    db.execute(
        "DELETE FROM album_group_members WHERE item_id=?",
        [item.id.to_string()],
    )
    .map_err(storage)?;
    use collector_app::{ReviewLevel, review_reasons as R};
    let has_cover = item
        .assets
        .iter()
        .any(|asset| asset.kind == AssetKind::Cover);
    let module = item.domain.module.0.as_str();
    let used = collector_app::review_reasons_for(module);
    let identification = current_game_identification(db, item)?;
    let missing_audio = collector_app::entry_missing_audio(item);
    // Albums made of several imports need a disc number for each.
    let unnumbered_discs = if used.contains(&R::DISCS_NEED_NUMBERS) && !item.deleted {
        let sources = collector_app::disc_sources(
            item,
            &current_file_manifests(db, item)?,
            &crate::provisional_imports::import_names_for_captures(
                db,
                &item.captures.iter().map(|c| c.id).collect::<Vec<_>>(),
            )?,
        );
        let overrides = record
            .as_ref()
            .and_then(|record| record.authority.domain_overrides.as_ref())
            .and_then(|data| data.payload.parse().ok())
            .unwrap_or_default();
        collector_app::discs_unnumbered(&sources, &overrides).then_some(sources.len())
    } else {
        None
    };
    // AccurateRip results: recording one re-saves the entry, so the reason
    // changes in the same step as the result.
    let mut checks = Vec::new();
    for representation in item.captures.iter().flat_map(|c| &c.representations) {
        if let Some(record) = current_observation(
            db,
            representation,
            collector_app::review_states::AUDIO_CHECK_OPERATION,
        )? {
            checks.push(record);
        }
    }
    let audio_checks = collector_app::review_states::recorded_audio_check_reasons(&checks);
    // Without a metadata record there are no candidates to weigh yet.
    let mut reasons = Vec::new();
    if let Some((reason, _)) = &missing_audio {
        // Nothing to play says why there is no name or cover.
        reasons.push(*reason);
    } else {
        if item.title.trim().is_empty() {
            reasons.push(R::MISSING_NAME);
        }
        if !has_cover {
            reasons.push(R::MISSING_ARTWORK);
        }
    }
    db.execute(
        "DELETE FROM metadata_language_display WHERE item_id=?",
        [item.id.to_string()],
    )
    .map_err(storage)?;
    db.execute(
        "DELETE FROM album_group_separations WHERE owner_id=?",
        [item.id.to_string()],
    )
    .map_err(storage)?;
    let had_record = record.is_some();
    if let Some(record) = record {
        let authority = collector_app::metadata_authority_for_inventory(item, &record)?;
        // "These are separate" covers every pair among the entry and the
        // entries it named, in both directions.
        let mut separate = authority.separate_entries.clone();
        if !separate.is_empty() && !item.deleted {
            separate.push(item.id);
        }
        for left in &separate {
            for right in &separate {
                if left != right {
                    db.execute(
                        "INSERT OR IGNORE INTO album_group_separations VALUES(?,?,?)",
                        params![item.id.to_string(), left.to_string(), right.to_string()],
                    )
                    .map_err(storage)?;
                }
            }
        }
        let mut statement = db.prepare("SELECT record FROM metadata_candidates WHERE item_id=? ORDER BY candidate_key LIMIT 4097").map_err(storage)?;
        let history = statement
            .query_map([item.id.to_string()], |row| row.get::<_, String>(0))
            .map_err(storage)?
            .map(|row| {
                serde_json::from_str::<MetadataCandidateObservation>(&row.map_err(storage)?)
                    .map_err(storage)
            })
            .collect::<Result<Vec<_>>>()?;
        let candidates = history
            .iter()
            .filter(|value| {
                record
                    .current_candidates
                    .as_ref()
                    .is_none_or(|current| current.contains(&value.identity))
            })
            .cloned()
            .collect::<Vec<_>>();
        for album in if item.deleted {
            Default::default()
        } else {
            collector_app::music_membership_album_keys(item, &record, &history)?
        } {
            db.execute(
                "INSERT INTO album_group_members VALUES(?,?,?)",
                params![item.id.to_string(), item.collection_id.to_string(), album],
            )
            .map_err(storage)?;
        }
        let display = collector_app::resolve_record_metadata(item, &record, &history)?;
        let mut languages = std::collections::BTreeSet::from(["en".to_string()]);
        for language in history
            .iter()
            .filter_map(|candidate| candidate.title.language.as_ref())
        {
            languages.insert(
                language
                    .as_str()
                    .split('-')
                    .next()
                    .unwrap_or("en")
                    .to_ascii_lowercase(),
            );
        }
        if let Some(language) = &authority.automatic_language {
            languages.insert(
                language
                    .as_str()
                    .split('-')
                    .next()
                    .unwrap_or("en")
                    .to_ascii_lowercase(),
            );
        }
        for language in languages {
            let mut localized = record.clone();
            localized.authority.automatic_language = Some(LanguageTag::new(&language)?);
            let display = collector_app::resolve_record_metadata(item, &localized, &history)?;
            db.execute(
                "INSERT INTO metadata_language_display VALUES(?,?,?,?,?)",
                params![
                    item.id.to_string(),
                    language,
                    display.title.value,
                    display
                        .subtitle
                        .map(|value| value.value)
                        .unwrap_or_default(),
                    display.title.value.to_lowercase()
                ],
            )
            .map_err(storage)?;
        }

        let language = authority
            .automatic_language
            .as_ref()
            .map_or("en", LanguageTag::as_str)
            .to_string();
        reasons = collector_app::metadata_health(collector_app::MetadataHealthInput {
            module: &item.domain.module.0,
            authority: &authority,
            display: &display,
            current_candidates: &candidates,
            language: &language,
            has_cover,
            last_lookup_no_match: last_refresh_no_match(db, item.collection_id, item.id)?,
            identification: identification.as_ref(),
            partial_saved_format: partial_saved_format(db, item.id)?,
            missing_audio: missing_audio
                .as_ref()
                .map(|(reason, files)| (*reason, files.as_str())),
            unnumbered_discs,
            checks: &audio_checks,
            music_source: collector_app::imported_music_source(item),
        })?
        .reasons;
    } else if let Some(identification) = &identification {
        reasons.extend(collector_app::game_identification_reasons(
            identification,
            false,
        ));
        if reasons.len() > 1 {
            reasons.retain(|reason| *reason != R::MISSING_NAME);
        }
    }
    // Without a metadata record the shared policy did not run; add the one
    // reason that does not depend on metadata.
    if !had_record && partial_saved_format(db, item.id)? {
        reasons.push(R::PARTIAL_SAVED_FORMAT);
    }
    if !had_record && unnumbered_discs.is_some() {
        reasons.push(R::DISCS_NEED_NUMBERS);
    }
    if !had_record {
        reasons.extend(audio_checks.iter().copied());
    }
    // A collection type only ever shows the reasons it uses.
    reasons.retain(|reason| used.contains(reason));
    let waiting_for_setup = reasons
        .iter()
        .any(|reason| collector_app::review_reason_level(module, *reason) == ReviewLevel::Setup);
    let setup_system = identification
        .as_ref()
        .filter(|_| waiting_for_setup)
        .map(collector_app::catalog_wait_key);
    let mut details = std::collections::BTreeMap::new();
    for reason in &reasons {
        let facts = collector_app::stored_reason_facts(
            module,
            *reason,
            missing_audio.as_ref(),
            identification.as_ref(),
        );
        if !facts.is_empty() {
            details.insert(reason.key(), facts);
        }
    }
    let level = |wanted: &[ReviewLevel]| {
        reasons
            .iter()
            .any(|reason| wanted.contains(&collector_app::review_reason_level(module, *reason)))
    };
    db.execute("INSERT INTO metadata_health(item_id,collection_id,title_key,reasons,needs_attention,polish,setup,blocked,setup_system,details) VALUES(?,?,?,?,?,?,?,?,?,?) ON CONFLICT(item_id) DO UPDATE SET collection_id=excluded.collection_id,title_key=excluded.title_key,reasons=excluded.reasons,needs_attention=excluded.needs_attention,polish=excluded.polish,setup=excluded.setup,blocked=excluded.blocked,setup_system=excluded.setup_system,details=excluded.details",params![item.id.to_string(),item.collection_id.to_string(),item.title.to_lowercase(),serde_json::to_string(&reasons).map_err(storage)?,level(&[ReviewLevel::Blocked,ReviewLevel::Decision]),level(&[ReviewLevel::Polish]),level(&[ReviewLevel::Setup]),level(&[ReviewLevel::Blocked]),setup_system,(!details.is_empty()).then(|| serde_json::to_string(&details)).transpose().map_err(storage)?]).map_err(storage)?;
    Ok(())
}

/// Whether the entry's newest recorded lookup found nothing, from the lookup
/// history (an authority record carries only the lookup published with it,
/// so any later edit would otherwise forget the result).
pub(crate) fn last_refresh_no_match(
    db: &Connection,
    collection: CollectionId,
    item: ItemId,
) -> Result<bool> {
    let mut stmt = db
        .prepare("SELECT rowid,record FROM metadata_refreshes WHERE collection_id=? AND item_id=?")
        .map_err(storage)?;
    let rows = stmt
        .query_map(params![collection.to_string(), item.to_string()], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    let latest = rows
        .into_iter()
        .filter_map(|(rowid, raw)| {
            serde_json::from_str::<collector_core::MetadataRefreshObservation>(&raw)
                .ok()
                .map(|obs| (obs.observed_at, rowid, obs.outcome))
        })
        .max_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    Ok(matches!(
        latest.map(|(_, _, outcome)| outcome),
        Some(collector_core::MetadataRefreshOutcome::NoMatch)
    ))
}

/// Work out every entry's saved review reasons again, once, after the reason
/// rules changed (types scope their reasons; files with nothing to play,
/// disc numbers, AccurateRip results and catalog systems became reasons or
/// facts; a typed name no longer conflicts with the files' own tags). Every
/// entry is covered, in id order, 200 per step; the last id done is saved
/// with each step, so an interrupted pass resumes there.
/// Reads catalog and private rows only, never file contents.
pub(crate) fn refresh_review_reasons(db: &Connection) -> Result<()> {
    const DONE: &str = "metadata_health_reasons_v5";
    const AFTER: &str = "metadata_health_reasons_v5_after";
    let done: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM private.settings WHERE key=?)",
            [DONE],
            |row| row.get(0),
        )
        .map_err(storage)?;
    if done {
        return Ok(());
    }
    loop {
        let after: String = db
            .query_row(
                "SELECT value FROM private.settings WHERE key=?",
                [AFTER],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?
            .unwrap_or_default();
        let tx = db.unchecked_transaction().map_err(storage)?;
        let records = {
            let mut statement = tx
                .prepare("SELECT id,record FROM items WHERE id>? ORDER BY id LIMIT 200")
                .map_err(storage)?;
            statement
                .query_map([&after], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(storage)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(storage)?
        };
        let Some((last, _)) = records.last().cloned() else {
            tx.execute(
                "INSERT INTO private.settings(key,value) VALUES(?,'1')",
                [DONE],
            )
            .map_err(storage)?;
            tx.execute("DELETE FROM private.settings WHERE key=?", [AFTER])
                .map_err(storage)?;
            return tx.commit().map_err(storage);
        };
        for (_, record) in records {
            let mut item: Item = serde_json::from_str(&record).map_err(storage)?;
            crate::hydrate_captures(&tx, &mut item)?;
            project_health(&tx, &item)?;
        }
        tx.execute(
            "INSERT INTO private.settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![AFTER, last],
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
}

pub(crate) fn install_read_clock(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE INDEX IF NOT EXISTS snapshot_response_lookup ON snapshots(collection_id,json_extract(record,'$.digest.hex'),json_extract(record,'$.acquisition_key'),id);").map_err(storage)?;
    // Per-entry metadata reads now use `library_entry_versions` for catalog
    // changes; drop the legacy server-wide catalog clock and its triggers so
    // catalog writes don't pay an extra update on every commit.
    for table in [
        "items",
        "captures",
        "metadata_authorities",
        "metadata_candidates",
        "metadata_refreshes",
        "processing_observations",
        "assets",
        "works",
        "editions",
        "collections",
        "evidence",
        "album_group_members",
    ] {
        for operation in ["INSERT", "UPDATE", "DELETE"] {
            db.execute_batch(&format!(
                "DROP TRIGGER IF EXISTS main.metadata_read_{table}_{operation};"
            ))
            .map_err(storage)?;
        }
    }
    db.execute_batch("DROP TABLE IF EXISTS main.metadata_read_clock;")
        .map_err(storage)?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS private.metadata_read_clock(token TEXT NOT NULL);INSERT INTO private.metadata_read_clock SELECT hex(randomblob(16)) WHERE NOT EXISTS(SELECT 1 FROM private.metadata_read_clock);").map_err(storage)?;
    for table in ["grants", "metadata_preferences", "users"] {
        for operation in ["INSERT", "UPDATE", "DELETE"] {
            db.execute_batch(&format!("CREATE TRIGGER IF NOT EXISTS private.metadata_read_{table}_{operation} AFTER {operation} ON {table} BEGIN UPDATE metadata_read_clock SET token=hex(randomblob(16)); END;")).map_err(storage)?;
        }
    }
    Ok(())
}

fn preparation_summary_state(state: i64) -> collector_app::LibrarySummaryState {
    use collector_app::LibrarySummaryState::*;
    match state {
        0 => Ready,
        1 => Retrying,
        _ => Pending,
    }
}

/// Recompute review flags that older releases kept after the user picked a
/// match. Only rows still flagged for match doubt can change, so this reads a
/// handful of items instead of rebuilding the catalog, and runs once.
pub(crate) fn refresh_picked_match_flags(db: &Connection) -> Result<()> {
    const DONE: &str = "metadata_health_picked_matches";
    let done: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM private.settings WHERE key=?)",
            [DONE],
            |row| row.get(0),
        )
        .map_err(storage)?;
    if done {
        return Ok(());
    }
    let tx = db.unchecked_transaction().map_err(storage)?;
    let records = {
        let mut statement = tx
            .prepare(
                "SELECT i.record FROM metadata_health h JOIN items i ON i.id=h.item_id
                 WHERE instr(h.reasons,'album_ambiguity')>0 OR instr(h.reasons,'incomplete_provider_information')>0",
            )
            .map_err(storage)?;
        statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?
    };
    for record in records {
        let mut item: Item = serde_json::from_str(&record).map_err(storage)?;
        crate::hydrate_captures(&tx, &mut item)?;
        project_health(&tx, &item)?;
    }
    tx.execute(
        "INSERT INTO private.settings(key,value) VALUES(?,'1')",
        [DONE],
    )
    .map_err(storage)?;
    tx.commit().map_err(storage)
}

#[cfg(test)]
mod tests {
    use super::ENTRY_IMPORTS;
    use rusqlite::{Connection, params};

    fn ids(db: &Connection, sql: &str) -> Vec<String> {
        db.prepare(sql)
            .unwrap()
            .query_map(params!["u", "e"], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    }

    /// The entry's imports read through the union are exactly those the
    /// earlier OR across the two tables found: aimed at the entry, attached
    /// to it, or both, and never another entry's or another person's.
    #[test]
    fn entry_imports_union_matches_the_or_it_replaced() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "ATTACH ':memory:' AS private;
             CREATE TABLE private.imports(id TEXT PRIMARY KEY,user_id TEXT,item_id TEXT,phase TEXT,created_at INTEGER);
             CREATE INDEX private.imports_item_owner_phase ON imports(item_id,user_id,phase);
             CREATE INDEX private.imports_owner_order ON imports(user_id,created_at,id);
             CREATE TABLE private.guided_ingest_intents(import_id TEXT PRIMARY KEY,target_item_id TEXT,cancelled INTEGER);
             CREATE INDEX private.guided_ingest_item_activity ON guided_ingest_intents(target_item_id,cancelled);",
        )
        .unwrap();
        // (import, owner, attached entry, intent's entry, cancelled intent)
        type Row<'a> = (&'a str, &'a str, Option<&'a str>, Option<&'a str>, bool);
        let rows: &[Row] = &[
            ("aimed", "u", None, Some("e"), false),
            ("attached", "u", Some("e"), None, false),
            ("both", "u", Some("e"), Some("e"), false),
            ("moved-away", "u", Some("other"), Some("e"), false),
            ("moved-here", "u", Some("e"), Some("other"), false),
            ("cancelled-intent", "u", Some("e"), Some("e"), true),
            ("someone-else", "v", Some("e"), Some("e"), false),
            ("elsewhere", "u", Some("other"), Some("other"), false),
            ("no-intent-elsewhere", "u", Some("other"), None, false),
        ];
        for (index, (id, user, item, target, cancelled)) in rows.iter().enumerate() {
            db.execute(
                "INSERT INTO private.imports VALUES(?,?,?,'published',?)",
                params![id, user, item, index as i64],
            )
            .unwrap();
            if let Some(target) = target {
                db.execute(
                    "INSERT INTO private.guided_ingest_intents VALUES(?,?,?)",
                    params![id, target, cancelled],
                )
                .unwrap();
            }
        }
        let rest = "LEFT JOIN private.guided_ingest_intents g ON g.import_id=imports.id WHERE";
        let tail = "imports.user_id=?1 AND COALESCE(g.cancelled,0)=0 ORDER BY imports.created_at";
        let before = ids(
            &db,
            &format!(
                "SELECT imports.id FROM private.imports imports {rest} (g.target_item_id=?2 OR imports.item_id=?2) AND {tail}"
            ),
        );
        let after = ids(
            &db,
            &format!("SELECT imports.id FROM {ENTRY_IMPORTS} {rest} {tail}"),
        );
        assert_eq!(after, before);
        assert_eq!(
            before,
            ["aimed", "attached", "both", "moved-away", "moved-here"]
        );
        // Each table is read through its entry index, not by scanning
        // every import the person ever made.
        let plan = db
            .prepare(&format!(
                "EXPLAIN QUERY PLAN SELECT imports.id FROM {ENTRY_IMPORTS} {rest} {tail}"
            ))
            .unwrap()
            .query_map(params!["u", "e"], |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
            .join("\n");
        assert!(plan.contains("guided_ingest_item_activity"), "{plan}");
        assert!(plan.contains("imports_item_owner_phase"), "{plan}");
        assert!(!plan.contains("imports_owner_order"), "{plan}");
    }
}
