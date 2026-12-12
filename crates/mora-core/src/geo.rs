//! Offline lookup using the GeoNames cities catalog (https://www.geonames.org/,
//! CC BY 4.0), embedded by reverse_geocoder. Never sends a coordinate off-device.
mod names;

use reverse_geocoder::{Locations, ReverseGeocoder};
use std::sync::LazyLock;

static CITIES: LazyLock<Locations> = LazyLock::new(Locations::from_memory);
static INDEX: LazyLock<ReverseGeocoder<'static>> = LazyLock::new(|| ReverseGeocoder::new(&CITIES));

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPlace {
    pub city: String,
    pub country: String,
    pub country_code: String,
    pub place_name: String,
    pub place_name_zh: String,
}

// Smaller destinations missing from the population-based catalog.
const DESTINATIONS: &[(f64, f64, &str, &str)] = &[
    (68.154, 14.201, "NO", "Henningsvær"),
    (69.301, 17.604, "NO", "Senja"),
    (60.862, 7.114, "NO", "Flåm"),
    (-44.004, 170.477, "NZ", "Tekapo"),
    (-44.671, 167.926, "NZ", "Milford Sound"),
    (43.825, 87.617, "CN", "Urumqi"),
    (50.941, 6.959, "DE", "Cologne"),
    (35.232, 139.107, "JP", "Hakone"),
    (35.497, 138.755, "JP", "Fujikawaguchiko"),
];

pub fn lookup_place(lat: f64, lng: f64) -> Option<ResolvedPlace> {
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lng) {
        return None;
    }
    // The index reports squared degrees. Use great-circle distance for the
    // cutoff and for comparison with supplemental destinations.
    let distance = |y: f64, x: f64| {
        let h = ((lat - y).to_radians() / 2.0).sin().powi(2)
            + lat.to_radians().cos()
                * y.to_radians().cos()
                * ((lng - x).to_radians() / 2.0).sin().powi(2);
        12_742.0 * h.sqrt().min(1.0).asin()
    };
    let r = INDEX.search((lat, lng))?.record;
    let mut nearest = (distance(r.lat, r.lon), r.cc.as_str(), r.name.as_str());
    for &(y, x, cc, name) in DESTINATIONS {
        let km = distance(y, x);
        if km < nearest.0 {
            nearest = (km, cc, name);
        }
    }
    let (km, cc, name) = nearest;
    if km > 120.0 {
        return None;
    }
    let (country, country_zh) = names::country(cc)?;
    let city = match (cc, name) {
        ("HK", _) => "Hong Kong",
        ("MO", _) => "Macau",
        ("SG", _) => "Singapore",
        ("NO", "Tromso") => "Tromsø",
        ("NO", "Svolvaer") => "Svolvær",
        ("NO", "Alesund") => "Ålesund",
        ("NO", "Skaland") => "Senja",
        ("JP", "Hirara") => "Miyakojima",
        ("KR", "Jeju-si") => "Jeju",
        ("JP", name) => name.strip_suffix("-shi").unwrap_or(name),
        (
            "CN",
            "Shahe" | "Nanshan" | "Shekou" | "Taoyuan" | "Futian" | "Luohu" | "Baoan"
            | "Longhua" | "Longgang" | "Yantian" | "Guangming" | "Pingshan" | "Xili"
            | "Bantian" | "Buji" | "Shajing" | "Songgang" | "Guanlan" | "Pinghu" | "Henggang"
            | "Kuichong" | "Dapeng",
        ) if r.admin1 == "Guangdong" => "Shenzhen",
        ("CN", "Kashi") if r.admin1 == "Xinjiang" => "Kashgar",
        ("CN", "Rikaze") => "Shigatse",
        ("CN", "Shazhou") if r.admin1 == "Gansu" => "Dunhuang",
        ("TW", "Hualian") => "Hualien",
        ("IT", "Milano") => "Milan",
        ("IT", "Napoli") => "Naples",
        ("ES", "Sevilla") => "Seville",
        ("CH", "Geneve") => "Geneva",
        ("CH", "Luzern") => "Lucerne",
        ("BE", "Brugge") => "Bruges",
        ("TH", "Phatthaya") => "Pattaya",
        ("LA", "Louangphabang") => "Luang Prabang",
        _ => name,
    };
    let zh = names::city_zh(cc, city);
    let place_name = if city == country {
        city.into()
    } else {
        format!("{city}, {country}")
    };
    let place_name_zh = if zh == country_zh {
        zh.into()
    } else {
        format!("{zh} · {country_zh}")
    };
    Some(ResolvedPlace {
        city: city.into(),
        country: country.into(),
        country_code: cc.into(),
        place_name,
        place_name_zh,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn travel_destinations_and_distance_guard() {
        for (lat, lng, code, en, zh) in [
            (
                78.22,
                15.63,
                "SJ",
                "Longyearbyen, Svalbard",
                "朗伊尔城 · 斯瓦尔巴",
            ),
            (
                -45.03,
                168.66,
                "NZ",
                "Queenstown, New Zealand",
                "皇后镇 · 新西兰",
            ),
            (35.68, 139.76, "JP", "Tokyo, Japan", "东京 · 日本"),
            (34.69, 135.50, "JP", "Osaka, Japan", "大阪 · 日本"),
            (33.59, 130.40, "JP", "Fukuoka, Japan", "福冈 · 日本"),
            (69.65, 18.96, "NO", "Tromsø, Norway", "特罗姆瑟 · 挪威"),
            (22.54, 114.06, "CN", "Shenzhen, China", "深圳 · 中国"),
            (22.54, 113.98, "CN", "Shenzhen, China", "深圳 · 中国"),
            (22.37, 114.11, "HK", "Hong Kong", "香港"),
            (1.35, 103.82, "SG", "Singapore", "新加坡"),
            (
                -44.67,
                167.93,
                "NZ",
                "Milford Sound, New Zealand",
                "米尔福德峡湾 · 新西兰",
            ),
        ] {
            let place = lookup_place(lat, lng).unwrap();
            assert_eq!(
                (
                    place.country_code.as_str(),
                    place.place_name.as_str(),
                    place.place_name_zh.as_str()
                ),
                (code, en, zh)
            );
        }
        assert_eq!(lookup_place(0.0, -160.0), None);
        assert_eq!(lookup_place(f64::NAN, 0.0), None);
    }
}
