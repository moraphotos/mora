//! RAW + camera JPEG + edited export stacking, tuned to the
//! `Albums/<trip>/…` + `Edited_JPG/<trip>/…` archive layout.

use std::collections::HashMap;

pub const RAW_EXTENSIONS: &[&str] = &["dng", "raf", "arw", "cr2", "cr3", "nef"];
pub const IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp", "heic", "heif", "hif"];
pub const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mov"];
pub const BUCKETS: &[&str] = &["Albums", "Edited_JPG"];
const EDITED_BUCKET: &str = "Edited_JPG";

/// Suffixes stripped from a stem; `true` marks the file as an edit.
const STEM_SUFFIXES: &[(&str, bool)] = &[
    ("_edited", true),
    ("-edit", true),
    ("-enhanced-sr", true),
    ("-enhanced-nr", true),
    ("-hdr", false),
    ("-pano", false),
];

fn extension(rel_path: &str) -> String {
    let name = file_name(rel_path);
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

pub fn file_name(rel_path: &str) -> &str {
    let clean = rel_path.split('#').next().unwrap_or(rel_path);
    clean.rsplit('/').next().unwrap_or(clean)
}

pub fn is_raw(rel_path: &str) -> bool {
    RAW_EXTENSIONS.contains(&extension(rel_path).as_str())
}

/// Returns `(bucket, path inside bucket)`.
fn split_bucket(rel_path: &str) -> (Option<&'static str>, &str) {
    if let Some((first, rest)) = rel_path.split_once('/') {
        for b in BUCKETS {
            if first.eq_ignore_ascii_case(b) {
                return (Some(b), rest);
            }
        }
    }
    (None, rel_path)
}

/// Canonical trip folder: first directory after stripping `Albums/` or `Edited_JPG/`.
pub fn trip_folder(rel_path: &str) -> String {
    let (_, rest) = split_bucket(rel_path);
    match rest.split_once('/') {
        Some((dir, _)) => dir.to_string(),
        None => String::new(),
    }
}

/// Lowercased stem with edit/merge suffixes stripped; flag = had an edit suffix.
pub fn normalize_stem(name: &str) -> (String, bool) {
    let mut stem = name
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(name)
        .to_lowercase();
    let mut edited = false;
    loop {
        let mut changed = false;
        for (suffix, is_edit) in STEM_SUFFIXES {
            if stem.len() > suffix.len() && stem.ends_with(suffix) {
                stem.truncate(stem.len() - suffix.len());
                edited |= is_edit;
                changed = true;
            }
        }
        if !changed {
            return (stem, edited);
        }
    }
}

pub fn classify_role(rel_path: &str) -> &'static str {
    let (bucket, _) = split_bucket(rel_path);
    let (_, edited) = normalize_stem(file_name(rel_path));
    if bucket == Some(EDITED_BUCKET) || edited {
        "edit"
    } else if is_raw(rel_path) {
        "negative"
    } else {
        "camera"
    }
}

/// Cover priority: recipe > edit > camera > negative.
pub fn cover_priority(role: &str) -> i32 {
    match role {
        "recipe" => 4,
        "edit" => 3,
        "camera" => 2,
        _ => 1,
    }
}

/// Darkroom source priority: negative > camera > edit (recipes are never a source).
pub fn source_priority(role: &str) -> i32 {
    match role {
        "negative" => 4,
        "camera" => 3,
        "edit" => 2,
        _ => 0,
    }
}

/// SQL ORDER BY for picking a stack cover (alias `b`).
pub const COVER_ORDER_SQL: &str = "b.stack_pinned DESC,
    CASE b.stack_role WHEN 'recipe' THEN 4 WHEN 'edit' THEN 3 WHEN 'camera' THEN 2 ELSE 1 END DESC,
    (b.media_type = 'image') DESC, b.created_at DESC, b.id DESC";

/// SQL ORDER BY for picking the darkroom source (alias `b`).
pub const SOURCE_ORDER_SQL: &str = "CASE b.stack_role WHEN 'negative' THEN 4 WHEN 'camera' THEN 3 WHEN 'edit' THEN 2 ELSE 0 END DESC,
    (b.media_type = 'image') DESC, b.created_at ASC, b.id ASC";

pub struct StackInput {
    pub id: String,
    pub rel_path: String,
    pub role: String,
    pub taken_at: Option<String>,
    pub camera_model: Option<String>,
}

/// Group files into stacks. Returns `asset_id -> stack_id` (stack id = smallest member id).
pub fn compute_stacks(items: &[StackInput]) -> HashMap<String, String> {
    // Primary pass: (trip, normalized stem)
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut by_key: HashMap<(String, String), usize> = HashMap::new();
    for (i, it) in items.iter().enumerate() {
        let key = (
            trip_folder(&it.rel_path),
            normalize_stem(file_name(&it.rel_path)).0,
        );
        let g = *by_key.entry(key).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[g].push(i);
    }

    // Secondary pass: lone `edit` files join the unique stack in the same trip
    // with identical capture time + camera model.
    let mut moment_index: HashMap<(String, String, String), Vec<usize>> = HashMap::new();
    for (g, members) in groups.iter().enumerate() {
        let mut seen = Vec::new();
        for &i in members {
            let it = &items[i];
            if it.role == "edit" {
                continue;
            }
            if let (Some(t), Some(c)) = (&it.taken_at, &it.camera_model) {
                let key = (trip_folder(&it.rel_path), t.clone(), c.clone());
                if !seen.contains(&key) {
                    seen.push(key.clone());
                    moment_index.entry(key).or_default().push(g);
                }
            }
        }
    }
    for g in 0..groups.len() {
        if groups[g].len() != 1 {
            continue;
        }
        let it = &items[groups[g][0]];
        if it.role != "edit" {
            continue;
        }
        let (Some(t), Some(c)) = (&it.taken_at, &it.camera_model) else {
            continue;
        };
        let key = (trip_folder(&it.rel_path), t.clone(), c.clone());
        if let Some(cands) = moment_index.get(&key)
            && cands.len() == 1
            && cands[0] != g
        {
            let target = cands[0];
            let moved = std::mem::take(&mut groups[g]);
            groups[target].extend(moved);
        }
    }

    let mut out = HashMap::with_capacity(items.len());
    for members in groups.iter().filter(|m| !m.is_empty()) {
        let stack_id = members
            .iter()
            .map(|&i| items[i].id.as_str())
            .min()
            .unwrap_or_default()
            .to_string();
        for &i in members {
            out.insert(items[i].id.clone(), stack_id.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, path: &str, t: Option<&str>) -> StackInput {
        StackInput {
            id: id.into(),
            rel_path: path.into(),
            role: classify_role(path).into(),
            taken_at: t.map(String::from),
            camera_model: t.map(|_| "LEICA Q3".to_string()),
        }
    }

    #[test]
    fn stacks_raw_camera_and_edits_across_buckets() {
        assert_eq!(trip_folder("Albums/2024NZ/L1000310.DNG"), "2024NZ");
        assert_eq!(
            trip_folder("Edited_JPG/2024NZ/L1000310_edited.jpg"),
            "2024NZ"
        );
        assert_eq!(
            normalize_stem("L1000310-Enhanced-NR-Edit.jpg"),
            ("l1000310".into(), true)
        );
        assert_eq!(classify_role("Albums/2024NZ/L1000310.DNG"), "negative");
        assert_eq!(classify_role("Albums/2024NZ/L1000310.JPG"), "camera");
        assert_eq!(classify_role("Edited_JPG/2024NZ/L1000310.jpg"), "edit");

        let items = vec![
            item("a1", "Albums/2024NZ/L1000310.DNG", Some("t1")),
            item("a2", "Albums/2024NZ/L1000310.JPG", Some("t1")),
            item("a3", "Edited_JPG/2024NZ/L1000310_edited.jpg", None),
            item("a4", "Albums/2024NZ/L1000311.DNG", Some("t2")),
            item("a5", "Edited_JPG/2024NZ/Lake-Final.jpg", Some("t2")),
            item("a6", "Albums/2023JP/L1000310.DNG", None),
        ];
        let s = compute_stacks(&items);
        assert_eq!(s["a1"], "a1");
        assert_eq!(s["a2"], "a1");
        assert_eq!(s["a3"], "a1");
        assert_eq!(s["a5"], "a4"); // secondary pass: same capture moment + camera
        assert_eq!(s["a6"], "a6"); // different trip
    }
}
