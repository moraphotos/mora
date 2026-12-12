use super::*;
use crate::geo::{ResolvedPlace, lookup_place};

impl MoraDb {
    pub(super) fn write_location(
        conn: &Connection,
        id: &str,
        gps: Option<(f64, f64)>,
        place: Option<&ResolvedPlace>,
    ) -> Result<()> {
        let (lat, lng) = gps.unzip();
        conn.execute(
            "UPDATE assets SET latitude=?2, longitude=?3, place_city=?4, place_country=?5,
             place_country_code=?6, place_name=?7, place_name_zh=?8 WHERE id=?1",
            params![
                id,
                lat,
                lng,
                place.map(|p| &p.city),
                place.map(|p| &p.country),
                place.map(|p| &p.country_code),
                place.map(|p| &p.place_name),
                place.map(|p| &p.place_name_zh)
            ],
        )?;
        Ok(())
    }

    /// One pass, advancing past unresolvable coordinates as well as matches.
    /// No connection lock during lookup. Recheck coordinates before committing.
    pub fn backfill_missing_places(&self, batch_limit: usize) -> Result<usize> {
        let mut cursor = 0_i64;
        let mut resolved = 0;
        loop {
            let batch = {
                let conn = self.conn.lock().unwrap();
                let mut stmt = conn.prepare(
                    "SELECT rowid, id, latitude, longitude FROM assets WHERE rowid > ?1
                     AND trashed_at IS NULL AND place_name IS NULL AND latitude IS NOT NULL
                     AND longitude IS NOT NULL ORDER BY rowid LIMIT ?2",
                )?;
                stmt.query_map(params![cursor, batch_limit.clamp(1, 1000)], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, f64>(2)?,
                        r.get::<_, f64>(3)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
            };
            let Some(last) = batch.last() else {
                return Ok(resolved);
            };
            cursor = last.0;
            let matches: Vec<_> = batch
                .into_iter()
                .filter_map(|(_, id, y, x)| lookup_place(y, x).map(|p| (id, y, x, p)))
                .collect();
            if matches.is_empty() {
                continue;
            }
            let mut conn = self.conn.lock().unwrap();
            let tx = conn.transaction()?;
            {
                let mut update = tx.prepare(
                    "UPDATE assets SET place_city=?4, place_country=?5, place_country_code=?6,
                     place_name=?7, place_name_zh=?8 WHERE id=?1 AND latitude=?2 AND longitude=?3
                     AND trashed_at IS NULL AND place_name IS NULL",
                )?;
                for (id, y, x, p) in matches {
                    resolved += update.execute(params![
                        id,
                        y,
                        x,
                        p.city,
                        p.country,
                        p.country_code,
                        p.place_name,
                        p.place_name_zh
                    ])?;
                }
            }
            tx.commit()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_and_backfill_skip_ocean_rows_and_preserve_legacy_demo() -> Result<()> {
        let path = std::env::temp_dir().join(format!("mora-place-{}.db", Uuid::new_v4()));
        let db = MoraDb::open(&path)?;
        let owner = db.create_user("photos@test", "Owner")?;
        let v = db.create_vault("Library", VaultKind::Shared, &owner.id, None, false)?;
        let photo = |path: &str, lat, lng| ScannedFile {
            rel_path: path.into(),
            latitude: Some(lat),
            longitude: Some(lng),
            media_type: "image".into(),
            stack_role: "camera".into(),
            ..Default::default()
        };
        db.upsert_scanned_batch(
            &v.id,
            &owner.id,
            &[
                photo("sea.jpg", 0.0, -160.0),
                photo("city.jpg", 22.54, 114.06),
                photo("polar.jpg", 78.22, 15.63),
                photo("trash.jpg", 35.68, 139.76),
            ],
        )?;
        let city = db.get_asset_by_path(&v.id, "city.jpg")?;
        assert_eq!(city.place_city.as_deref(), Some("Shenzhen"));
        db.patch_asset(
            &city.id,
            &owner.id,
            AssetPatch {
                latitude: Some(62.47225),
                longitude: Some(6.15492),
                ..Default::default()
            },
        )?;
        assert!(db.search_lexical_ids("åLESUND")?.contains(&city.id));
        db.upsert_scanned_batch(&v.id, &owner.id, &[photo("city.jpg", 22.54, 114.06)])?;
        let trash = db.get_asset_by_path(&v.id, "trash.jpg")?;
        db.trash_asset(&trash.id, &owner.id, None)?;
        db.conn.lock().unwrap().execute_batch(
            "ALTER TABLE assets DROP COLUMN place_city;
             ALTER TABLE assets DROP COLUMN place_country;
             ALTER TABLE assets DROP COLUMN place_country_code;
             ALTER TABLE assets DROP COLUMN place_name;
             ALTER TABLE assets DROP COLUMN place_name_zh;",
        )?;
        db.prepare_readonly_snapshot()?;
        drop(db);
        {
            let demo = MoraDb::open_readonly(&path)?;
            assert!(demo.get_asset(&city.id)?.place_name.is_none());
            assert_eq!(demo.vault_timeline(&v.id, "all")?.len(), 3);
            assert!(demo.places(None, 40)?.is_empty());
        }
        let db = MoraDb::open(&path)?;
        assert_eq!(db.backfill_missing_places(1)?, 2);
        assert_eq!(db.backfill_missing_places(1)?, 0);
        assert_eq!(
            db.get_asset(&city.id)?.place_name_zh.as_deref(),
            Some("深圳 · 中国")
        );
        assert!(db.get_asset(&trash.id)?.place_name.is_none());
        assert!(
            db.search_lexical_ids("斯瓦尔巴")?
                .contains(&db.get_asset_by_path(&v.id, "polar.jpg")?.id)
        );
        drop(db);
        std::fs::remove_file(path).unwrap();
        Ok(())
    }
}
