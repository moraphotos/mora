use super::*;
use crate::{Memories, MemoryGroup, PlaceSummary};
use chrono::{Datelike, NaiveDate};
use std::collections::BTreeMap;

impl Asset {
    // search_covers already guarantees one live row per stack.
    pub(super) fn visible_cover(&self, vaults: Option<&HashSet<String>>) -> bool {
        !self.is_archived && vaults.is_none_or(|ids| ids.contains(&self.vault_id))
    }

    pub(super) fn score(&self) -> f64 {
        self.aesthetic_score
            .or(self.quality_score)
            .unwrap_or_default()
    }
}

impl From<&Asset> for TimelineItem {
    fn from(a: &Asset) -> Self {
        Self {
            id: a.id.clone(),
            stack_id: a.stack_id.clone(),
            stack_count: a.stack_count,
            stack_role: a.stack_role.clone(),
            has_raw: a.has_raw,
            has_edit: a.has_edit,
            media_type: a.media_type.clone(),
            duration_ms: a.duration_ms,
            captured_at: a.taken_at.unwrap_or(a.created_at).to_rfc3339(),
            width: a.width,
            height: a.height,
            dominant_color: a.dominant_color.clone(),
            camera_model: a.camera_model.clone(),
            has_gps: a.latitude.zip(a.longitude).is_some(),
            has_recipe: a.has_recipe,
            is_favorite: a.is_favorite,
            trip_folder: a.trip_folder.clone(),
            original_filename: stack::file_name(&a.rel_path).into(),
            place_name: a.place_name.clone(),
            place_name_zh: a.place_name_zh.clone(),
        }
    }
}

impl MoraDb {
    pub fn places(
        &self,
        vaults: Option<&HashSet<String>>,
        limit: usize,
    ) -> Result<Vec<PlaceSummary>> {
        let covers = self.search_covers()?;
        let mut groups = HashMap::new();
        for a in covers.iter().filter(|a| a.visible_cover(vaults)) {
            let (Some(name), Some(cc), Some(city), Some(country), Some(zh), Some(lat), Some(lng)) = (
                &a.place_name,
                &a.place_country_code,
                &a.place_city,
                &a.place_country,
                &a.place_name_zh,
                a.latitude,
                a.longitude,
            ) else {
                continue;
            };
            // Covers arrive newest first. Use that photo's coordinates for the pin.
            groups
                .entry((name, cc))
                .or_insert_with(|| PlaceSummary {
                    city: city.clone(),
                    country: country.clone(),
                    country_code: cc.clone(),
                    place_name: name.clone(),
                    place_name_zh: zh.clone(),
                    count: 0,
                    cover_asset_id: a.id.clone(),
                    lat,
                    lng,
                })
                .count += 1;
        }
        let mut groups: Vec<_> = groups.into_values().collect();
        groups.sort_unstable_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then_with(|| a.place_name.cmp(&b.place_name))
        });
        groups.truncate(limit);
        Ok(groups)
    }

    pub fn memories(
        &self,
        vaults: Option<&HashSet<String>>,
        date: NaiveDate,
        window_days: u32,
        per_year: usize,
    ) -> Result<Memories> {
        let window_days = window_days.min(14);
        let days: HashSet<_> = (-(window_days as i64)..=window_days as i64)
            .filter_map(|d| date.checked_add_signed(Duration::days(d)))
            .map(|d| (d.month(), d.day()))
            .collect();
        let covers = self.search_covers()?;
        let mut years = BTreeMap::<i32, Vec<&Asset>>::new();
        for a in covers.iter().filter(|a| a.visible_cover(vaults)) {
            if let Some(t) = a.taken_at
                && t.year() < date.year()
                && days.contains(&(t.month(), t.day()))
            {
                years.entry(t.year()).or_default().push(a);
            }
        }
        let exact = |a: &Asset| {
            a.taken_at
                .is_some_and(|t| (t.month(), t.day()) == (date.month(), date.day()))
        };
        let groups = years
            .into_iter()
            .rev()
            .map(|(year, mut photos)| {
                let years_ago = date.year() - year;
                let unit = if years_ago == 1 { "year" } else { "years" };
                photos.sort_unstable_by(|a, b| {
                    b.is_favorite
                        .cmp(&a.is_favorite)
                        .then_with(|| b.rating.cmp(&a.rating))
                        .then_with(|| b.score().total_cmp(&a.score()))
                        .then_with(|| exact(b).cmp(&exact(a)))
                        .then_with(|| a.id.cmp(&b.id))
                });
                let mut labels = HashMap::new();
                for a in &photos {
                    let label = a
                        .place_name
                        .as_ref()
                        .zip(a.place_name_zh.as_ref())
                        .or_else(|| {
                            (!a.trip_folder.is_empty()).then_some((&a.trip_folder, &a.trip_folder))
                        });
                    if let Some(label) = label {
                        *labels.entry(label).or_insert(0usize) += 1;
                    }
                }
                let (subtitle_en, subtitle_zh) = labels
                    .into_iter()
                    .max_by_key(|&(pair, count)| (count, pair))
                    .map(|((en, zh), _)| (en.clone(), zh.clone()))
                    .unzip();
                MemoryGroup {
                    year,
                    years_ago,
                    title_zh: format!("{years_ago} 年前 · {year}"),
                    title_en: format!("{years_ago} {unit} ago · {year}"),
                    subtitle_zh,
                    subtitle_en,
                    total_count: photos.len(),
                    cover_asset_id: photos[0].id.clone(),
                    items: photos
                        .into_iter()
                        .take(per_year.clamp(1, 50))
                        .map(TimelineItem::from)
                        .collect(),
                }
            })
            .collect();
        Ok(Memories {
            date,
            window_days,
            groups,
        })
    }
}
