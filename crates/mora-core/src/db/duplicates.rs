use super::search::Vector;
use super::*;
use crate::{DuplicateGroup, DuplicateItem, DuplicateMode, Duplicates};
use sha2::{Digest, Sha256};
use std::cmp::Reverse;

fn priority(a: &Asset) -> (bool, bool, i64, i64, i64, i64, Reverse<&str>) {
    (
        a.is_favorite,
        a.has_recipe || a.has_edit,
        a.rating,
        (a.score() * 10.0).round() as i64,
        a.width
            .unwrap_or_default()
            .saturating_mul(a.height.unwrap_or_default()),
        a.file_size,
        Reverse(&a.id),
    )
}

struct Cluster<'a> {
    members: Vec<&'a Asset>,
    similarity: f32,
    kind: &'static str,
    bytes: i64,
}

impl<'a> Cluster<'a> {
    fn new(mut members: Vec<&'a Asset>, kind: &'static str, similarity: f32) -> Self {
        members.sort_unstable_by_key(|a| Reverse(priority(a)));
        let bytes = members.iter().skip(1).map(|a| a.file_size).sum();
        Self {
            members,
            kind,
            similarity,
            bytes,
        }
    }

    fn into_group(self) -> DuplicateGroup {
        let mut ids: Vec<_> = self.members.iter().map(|a| a.id.as_str()).collect();
        ids.sort_unstable();
        let digest = Sha256::digest(ids.join("\0"));
        let keep = self.members[0];
        DuplicateGroup {
            id: format!("dup_{:x}", &digest)[..28].to_owned(),
            kind: self.kind,
            similarity: self.similarity,
            recommended_keep_id: keep.id.clone(),
            reclaimable_bytes: self.bytes,
            captured_at: keep.taken_at,
            items: self
                .members
                .into_iter()
                .map(|a| DuplicateItem {
                    id: a.id.clone(),
                    stack_id: a.stack_id.clone(),
                    stack_count: a.stack_count,
                    stack_role: a.stack_role.clone(),
                    has_raw: a.has_raw,
                    has_edit: a.has_edit,
                    has_recipe: a.has_recipe,
                    is_favorite: a.is_favorite,
                    rating: a.rating,
                    width: a.width,
                    height: a.height,
                    file_size: a.file_size,
                    media_type: a.media_type.clone(),
                    captured_at: a.taken_at,
                    camera_model: a.camera_model.clone(),
                    original_filename: stack::file_name(&a.rel_path).into(),
                    trip_folder: a.trip_folder.clone(),
                    dominant_color: a.dominant_color.clone(),
                    is_blurry: a.is_blurry,
                })
                .collect(),
        }
    }
}

type Timed<'a, 'b> = (&'a Asset, DateTime<Utc>, Vector<'b>);

const MAX_BURST_CLUSTER_SIZE: usize = 16;

/// Anchor-bounded burst clustering: every member in a burst must stay within
/// `window` of the anchor frame and meet `threshold` against the anchor itself.
/// Avoids single-linkage snowballing across an entire walk or trip while
/// keeping cluster sizes manageable for side-by-side human triage.
fn burst_clusters<'a>(
    timed: &[Timed<'a, '_>],
    window: Duration,
    threshold: f32,
) -> Vec<Cluster<'a>> {
    let n = timed.len();
    let mut assigned = vec![false; n];
    let mut clusters = Vec::new();
    for i in 0..n {
        if assigned[i] {
            continue;
        }
        let (anchor, t0, v0) = timed[i];
        let mut members = vec![anchor];
        let mut min_sim = 1.0_f32;
        for j in (i + 1)..n {
            if members.len() >= MAX_BURST_CLUSTER_SIZE {
                break;
            }
            let (cand, tj, vj) = timed[j];
            if cand.vault_id != anchor.vault_id || tj - t0 > window {
                break;
            }
            if assigned[j] {
                continue;
            }
            let score = v0.similarity(vj);
            if score >= threshold {
                assigned[j] = true;
                min_sim = min_sim.min(score);
                members.push(cand);
            }
        }
        if members.len() > 1 {
            assigned[i] = true;
            clusters.push(Cluster::new(members, "similar", min_sim));
        }
    }
    clusters
}

impl MoraDb {
    pub fn duplicates(
        &self,
        vaults: Option<&HashSet<String>>,
        mode: DuplicateMode,
        threshold: f32,
        window_secs: i64,
        limit: usize,
    ) -> Result<Duplicates> {
        let threshold = if threshold.is_finite() {
            threshold.clamp(0.85, 0.995)
        } else {
            0.975
        };
        let window = Duration::seconds(window_secs.clamp(30, 86400));
        let covers = self.search_covers()?;
        let mut groups = Vec::new();
        let mut hashes = HashMap::with_capacity(covers.len());
        let mut identical: HashMap<&str, Vec<&Asset>> = HashMap::new();
        let mut candidates = Vec::new();
        for a in covers.iter().filter(|a| a.visible_cover(vaults)) {
            // Legacy fast: values identify paths and mtimes, not file content.
            if let Some(hash) = a
                .sha256
                .as_deref()
                .filter(|s| !s.is_empty() && !s.starts_with("fast:"))
            {
                if let Some(previous) = hashes.insert(hash, a) {
                    identical.entry(hash).or_default().push(previous);
                }
            } else {
                candidates.push(a);
            }
        }
        for (hash, last) in hashes {
            if let Some(mut members) = identical.remove(hash) {
                members.push(last);
                // Contract identical files to the keeper for burst analysis.
                // Each discarded file contributes to reclaimable bytes once.
                let group = Cluster::new(members, "exact", 1.0);
                candidates.push(group.members[0]);
                if mode != DuplicateMode::Similar {
                    groups.push(group);
                }
            } else {
                candidates.push(last);
            }
        }
        if mode != DuplicateMode::Exact {
            let embeddings = self.cached_embeddings()?;
            let mut timed: Vec<_> = candidates
                .into_iter()
                .filter_map(|a| Some((a, a.taken_at?, embeddings.siglip(&a.id)?)))
                .collect();
            timed.sort_unstable_by_key(|(a, t, _)| (&a.vault_id, *t, &a.id));
            groups.extend(burst_clusters(&timed, window, threshold));
        }
        groups.sort_unstable_by_key(|g| (g.kind != "exact", Reverse(g.bytes), &g.members[0].id));
        let total_groups = groups.len();
        let total_reclaimable_bytes = groups.iter().map(|g| g.bytes).sum();
        Ok(Duplicates {
            mode,
            threshold,
            total_groups,
            total_reclaimable_bytes,
            groups: groups
                .into_iter()
                .take(limit.clamp(1, 200))
                .map(Cluster::into_group)
                .collect(),
        })
    }
}

#[cfg(all(test, not(debug_assertions)))]
#[test]
fn warm_cache_burst_workload() -> Result<()> {
    let db = MoraDb::open_in_memory()?;
    let owner = db.create_user("o@test", "Owner")?;
    let vault = db.create_vault("Library", VaultKind::Shared, &owner.id, None, false)?;
    {
        let conn = db.conn.lock().unwrap();
        let tx = conn.unchecked_transaction()?;
        // 22k distinct stacks, 15 second cadence, 768-dimensional features.
        tx.execute("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<22000)
          INSERT INTO assets(id,vault_id,uploaded_by_user_id,rel_path,sha256,mime_type,taken_at,created_at,stack_id)
          SELECT 'ast_'||i,?1,?2,i||'.jpg',printf('%064x',i),'image/jpeg',
          strftime('%Y-%m-%dT%H:%M:%SZ',i*15,'unixepoch'),'2023-01-01T00:00:00Z','ast_'||i FROM n",
          params![vault.id,owner.id])?;
        let mut stmt = tx.prepare("INSERT INTO asset_embeddings SELECT id,'siglip',768,?2,created_at FROM assets WHERE id=?1")?;
        let mut features = [0.0; 768];
        for i in 1..=22000 {
            features[i % 768] = 1.0;
            stmt.execute(params![format!("ast_{i}"), f32_slice_to_bytes(&features)])?;
            features[i % 768] = 0.0;
        }
        drop(stmt);
        tx.commit()?;
    }
    let run = || db.duplicates(None, DuplicateMode::All, 0.94, 900, 60);
    assert_eq!(run()?.total_groups, 0);
    for _ in 0..3 {
        let now = std::time::Instant::now();
        assert_eq!(run()?.total_groups, 0);
        eprintln!("22k warm, 60 neighbors: {:?}", now.elapsed());
    }
    Ok(())
}
