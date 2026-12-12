use super::*;

impl MoraDb {
    /// Legacy and cross-vault albums may have no vault_id or an explicit
    /// cover outside the album. Protect those titles, covers and counts too.
    pub fn restricted_albums(&self, allowed: &HashSet<String>) -> Result<HashSet<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "WITH allowed AS (SELECT value FROM json_each(?1))
             SELECT id FROM albums WHERE vault_id IS NOT NULL AND vault_id NOT IN allowed
             UNION SELECT al.id FROM albums al JOIN assets a ON a.id=al.cover_asset_id
                WHERE a.vault_id NOT IN allowed
             UNION SELECT aa.album_id FROM album_assets aa JOIN assets a ON aa.asset_id=a.id
                WHERE a.vault_id NOT IN allowed",
        )?;
        Ok(stmt
            .query_map([serde_json::to_string(allowed)?], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn check_album_inputs(&self, allowed: &HashSet<String>, ids: &[String]) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let denied: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM assets WHERE id IN (SELECT value FROM json_each(?1))
             AND vault_id NOT IN (SELECT value FROM json_each(?2)))",
            params![serde_json::to_string(ids)?, serde_json::to_string(allowed)?],
            |r| r.get(0),
        )?;
        if denied {
            return Err(MoraError::Forbidden("inaccessible album asset".into()));
        }
        Ok(())
    }

    pub fn reorder_album(&self, album_id: &str, ids: &[String]) -> Result<Album> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let album = Self::get_album_inner(&tx, album_id)?;
        let order = album_order(&album.sort_order);
        // Match by stack even if the caller supplies a cover that is not
        // itself an album member. First occurrence wins for repeated layers.
        let sql = format!(
            "WITH requested AS (
                 SELECT a.stack_id, MIN(j.key) AS pos FROM json_each(?2) j
                 JOIN assets a ON a.id=j.value GROUP BY a.stack_id
             ), s AS (
                 SELECT b.stack_id, MIN(aa.position) AS position
                 FROM album_assets aa JOIN assets b ON b.id=aa.asset_id
                 WHERE aa.album_id=?1 GROUP BY b.stack_id
             )
             SELECT s.stack_id FROM s
             JOIN assets a ON a.id=(SELECT b.id FROM assets b WHERE b.stack_id=s.stack_id
                 ORDER BY (b.trashed_at IS NULL) DESC, {COVER_ORDER_SQL} LIMIT 1)
             LEFT JOIN requested r ON r.stack_id=s.stack_id
             ORDER BY r.pos IS NULL, r.pos, {order}, s.stack_id"
        );
        let stacks = tx
            .prepare(&sql)?
            .query_map(params![album_id, serde_json::to_string(ids)?], |r| {
                r.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        {
            let mut stmt = tx.prepare(
                "UPDATE album_assets SET position=?3 WHERE album_id=?1
                 AND asset_id IN (SELECT id FROM assets WHERE stack_id=?2)",
            )?;
            for (i, stack) in stacks.iter().enumerate() {
                stmt.execute(params![album_id, stack, i + 1])?;
            }
        }
        tx.execute(
            "UPDATE albums SET sort_order='custom', updated_at=?2 WHERE id=?1",
            params![album_id, Utc::now().to_rfc3339()],
        )?;
        let updated = Self::get_album_inner(&tx, album_id)?;
        tx.commit()?;
        Ok(updated)
    }
}

pub(super) fn album_order(sort: &str) -> &'static str {
    match sort {
        "oldest" => "COALESCE(a.taken_at, a.created_at) ASC, a.rel_path ASC",
        "custom" => "s.position ASC, COALESCE(a.taken_at, a.created_at) DESC",
        _ => "COALESCE(a.taken_at, a.created_at) DESC, a.rel_path ASC",
    }
}
