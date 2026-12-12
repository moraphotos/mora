//! Search snapshots are shared by clones of a single database connection.
use super::{ASSET_SELECT_COLS, Asset, MoraDb, Result, cover_clause};
use rusqlite::Connection;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(super) struct SearchCache {
    data_version: i64,
    covers: Option<Arc<Vec<Asset>>>,
    live_stacks: Option<Arc<HashMap<String, String>>>,
    embeddings: Option<Arc<Embeddings>>,
}

impl MoraDb {
    pub(super) fn with_search_cache(conn: Connection) -> Self {
        let search = Arc::new(Mutex::new(SearchCache::default()));
        let cache = search.clone();
        // Runs under the connection lock, including for cascaded deletes and
        // writes made by scanners, review proposals and background indexers.
        conn.update_hook(Some(move |_, _: &str, table: &str, _| match table {
            "assets" => {
                let mut cache = cache.lock().unwrap();
                cache.covers = None;
                cache.live_stacks = None;
            }
            "recipes" | "asset_tags" => cache.lock().unwrap().covers = None,
            "asset_embeddings" => cache.lock().unwrap().embeddings = None,
            _ => {}
        }));
        Self {
            conn: Arc::new(Mutex::new(conn)),
            search,
        }
    }

    fn cached<T>(
        &self,
        slot: impl FnOnce(&mut SearchCache) -> &mut Option<Arc<T>>,
        load: impl FnOnce(&Connection) -> Result<T>,
    ) -> Result<Arc<T>> {
        let conn = self.conn.lock().unwrap();
        let mut cache = self.search.lock().unwrap();
        // The update hook only sees this connection. A separate CLI/server
        // connection committing to the same file changes SQLite's data_version.
        let version = conn.query_row("PRAGMA data_version", [], |r| r.get(0))?;
        if version != cache.data_version {
            *cache = SearchCache {
                data_version: version,
                ..Default::default()
            };
        }
        let entry = slot(&mut cache);
        if let Some(value) = entry {
            return Ok(value.clone());
        }
        let value = Arc::new(load(&conn)?);
        *entry = Some(value.clone());
        Ok(value)
    }

    /// Union of the regular and favorites timelines, in their shared order.
    /// Archived favorites are visible only when the favorites filter is on.
    pub fn search_covers(&self) -> Result<Arc<Vec<Asset>>> {
        self.cached(
            |c| &mut c.covers,
            |conn| {
                let sql = format!(
                    "SELECT {ASSET_SELECT_COLS} FROM assets a
                 WHERE a.trashed_at IS NULL AND (a.is_archived = 0 OR a.is_favorite = 1)
                   AND {}
                 ORDER BY COALESCE(a.taken_at, a.created_at) DESC, a.rel_path ASC",
                    cover_clause()
                );
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt
                    .query_map([], Self::row_to_asset)?
                    .collect::<std::result::Result<_, _>>()?;
                Self::hydrate_assets(conn, rows)
            },
        )
    }

    /// Unlike the purge tool's stack_map, scoring only considers live layers.
    pub fn search_stack_map(&self) -> Result<Arc<HashMap<String, String>>> {
        self.cached(
            |c| &mut c.live_stacks,
            |conn| {
                let mut stmt =
                    conn.prepare("SELECT id, stack_id FROM assets WHERE trashed_at IS NULL")?;
                Ok(stmt
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<std::result::Result<_, _>>()?)
            },
        )
    }

    pub(super) fn cached_embeddings(&self) -> Result<Arc<Embeddings>> {
        self.cached(|c| &mut c.embeddings, Embeddings::load)
    }

    pub fn score_semantic_embeddings(&self, query_vec: &[f32]) -> Result<HashMap<String, f32>> {
        let live = self.search_stack_map()?;
        let embeddings = self.cached_embeddings()?;
        // No database or cache locks during the dot products.
        let query_norm = norm(query_vec);
        let mut scores = HashMap::with_capacity(embeddings.rows.len());
        let mut start = 0;
        for row in &embeddings.rows {
            let v = &embeddings.values[start..row.end];
            start = row.end;
            if v.len() != query_vec.len() || !live.contains_key(&row.asset_id) {
                continue;
            }
            // Preserve cosine_similarity's f32 rounding, including its behavior
            // for tiny vectors. Normalizing individual components changes ties.
            let denom = query_norm * row.norm;
            let score = if denom <= 1e-8 {
                0.0
            } else {
                query_vec.iter().zip(v).fold(0.0, |dot, (x, y)| dot + x * y) / denom
            };
            scores.insert(row.asset_id.clone(), score);
        }
        Ok(scores)
    }
}

fn norm(v: &[f32]) -> f32 {
    v.iter().map(|x| x * x).sum::<f32>().sqrt()
}

struct EmbeddingRow {
    asset_id: String,
    model: String,
    end: usize,
    norm: f32,
}

#[derive(Default)]
pub(super) struct Embeddings {
    by_id: HashMap<String, usize>,
    rows: Vec<EmbeddingRow>,
    values: Vec<f32>,
}

#[derive(Clone, Copy)]
pub(super) struct Vector<'a> {
    values: &'a [f32],
    norm: f32,
    model: &'a str,
}

impl Vector<'_> {
    pub(super) fn similarity(self, other: Self) -> f32 {
        if self.model != other.model || self.values.len() != other.values.len() {
            return 0.0;
        }
        // Independent accumulators let LLVM vectorize long SigLIP dot products.
        let mut sums = [0.0; 16];
        let (a, tail) = self.values.as_chunks::<16>();
        let (b, other_tail) = other.values.as_chunks::<16>();
        for (x, y) in a.iter().zip(b) {
            for k in 0..16 {
                sums[k] += x[k] * y[k];
            }
        }
        let dot = tail
            .iter()
            .zip(other_tail)
            .fold(sums.iter().sum::<f32>(), |d, (x, y)| d + x * y);
        (dot / (self.norm * other.norm)).clamp(-1.0, 1.0)
    }
}

impl Embeddings {
    pub(super) fn siglip(&self, id: &str) -> Option<Vector<'_>> {
        let &i = self.by_id.get(id)?;
        let row = &self.rows[i];
        if !row.model.contains("siglip") || row.norm <= 1e-8 || !row.norm.is_finite() {
            return None;
        }
        let start = if i == 0 { 0 } else { self.rows[i - 1].end };
        Some(Vector {
            values: &self.values[start..row.end],
            norm: row.norm,
            model: &row.model,
        })
    }

    fn load(conn: &Connection) -> Result<Self> {
        let count: usize =
            conn.query_row("SELECT COUNT(*) FROM asset_embeddings", [], |r| r.get(0))?;
        let mut stmt =
            conn.prepare("SELECT asset_id, vector_blob, model_name FROM asset_embeddings")?;
        let mut rows = stmt.query([])?;
        let mut index = Self::default();
        while let Some(row) = rows.next()? {
            let blob = row.get_ref(1)?.as_blob().map_err(rusqlite::Error::from)?;
            if index.rows.is_empty() {
                index.by_id.reserve(count);
                index.rows.reserve_exact(count);
                index.values.reserve_exact(count * (blob.len() / 4));
            }
            let start = index.values.len();
            index.values.extend(
                blob.as_chunks::<4>()
                    .0
                    .iter()
                    .copied()
                    .map(f32::from_le_bytes),
            );
            let asset_id: String = row.get(0)?;
            index.by_id.insert(asset_id.clone(), index.rows.len());
            index.rows.push(EmbeddingRow {
                asset_id,
                model: row.get::<_, String>(2)?.to_ascii_lowercase(),
                end: index.values.len(),
                norm: norm(&index.values[start..]),
            });
        }
        Ok(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{VaultKind, db::cosine_similarity};

    #[test]
    fn search_tracks_embedding_writes_trash_restore_and_deletion() -> Result<()> {
        let db = MoraDb::open_in_memory()?;
        let owner = db.create_user("owner@example.com", "Owner")?;
        let vault = db.create_vault("Photos", VaultKind::Personal, &owner.id, None, false)?;
        let asset = db.insert_asset(
            &vault.id,
            &owner.id,
            "cat.jpg",
            "image/jpeg",
            None,
            None,
            None,
            None,
        )?;
        let reader = db.clone();
        let query = [0.25, 0.75];
        let score = || -> Result<Option<f32>> {
            Ok(reader
                .score_semantic_embeddings(&query)?
                .get(&asset.id)
                .copied())
        };
        let store = |vector: &[f32], text| {
            db.store_vision_result(
                &asset.id,
                "siglip",
                vector,
                text,
                None,
                None,
                false,
                &[],
                &[],
            )
        };

        assert_eq!(score()?, None);
        assert!(reader.search_covers()?[0].ocr_text.is_empty());
        store(&query, "cat")?;
        assert_eq!(score()?, Some(cosine_similarity(&query, &query)));
        assert_eq!(reader.search_covers()?[0].ocr_text, "cat");
        let replacement = [-0.75, 0.25];
        store(&replacement, "猫")?;
        let expected = Some(cosine_similarity(&query, &replacement));
        assert_eq!(score()?, expected);

        db.trash_asset(&asset.id, &owner.id, None)?;
        assert_eq!(score()?, None);
        assert!(reader.search_covers()?.is_empty());
        db.restore_asset(&asset.id, &owner.id)?;
        assert_eq!(score()?, expected);
        assert_eq!(reader.search_covers()?[0].ocr_text, "猫");

        db.conn.lock().unwrap().execute(
            "DELETE FROM asset_embeddings WHERE asset_id = ?1",
            [&asset.id],
        )?;
        assert_eq!(score()?, None);
        Ok(())
    }
}
