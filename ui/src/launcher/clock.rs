//! The world clock: `time in Paris`, `Japan local time` or `東京時間` answered with the time
//! there, from the system's time-zone tables, as Spotlight does.

use gtk::glib;

/// Places named in Chinese, and their zones; other places are looked up by the name the
/// system's tables give them.
const CHINESE: &[(&str, &str)] = &[
    ("臺北", "Asia/Taipei"),
    ("台北", "Asia/Taipei"),
    ("台灣", "Asia/Taipei"),
    ("臺灣", "Asia/Taipei"),
    ("東京", "Asia/Tokyo"),
    ("日本", "Asia/Tokyo"),
    ("首爾", "Asia/Seoul"),
    ("韓國", "Asia/Seoul"),
    ("北京", "Asia/Shanghai"),
    ("上海", "Asia/Shanghai"),
    ("中國", "Asia/Shanghai"),
    ("香港", "Asia/Hong_Kong"),
    ("澳門", "Asia/Macau"),
    ("新加坡", "Asia/Singapore"),
    ("曼谷", "Asia/Bangkok"),
    ("泰國", "Asia/Bangkok"),
    ("杜拜", "Asia/Dubai"),
    ("印度", "Asia/Kolkata"),
    ("莫斯科", "Europe/Moscow"),
    ("倫敦", "Europe/London"),
    ("英國", "Europe/London"),
    ("巴黎", "Europe/Paris"),
    ("法國", "Europe/Paris"),
    ("柏林", "Europe/Berlin"),
    ("德國", "Europe/Berlin"),
    ("羅馬", "Europe/Rome"),
    ("紐約", "America/New_York"),
    ("芝加哥", "America/Chicago"),
    ("洛杉磯", "America/Los_Angeles"),
    ("舊金山", "America/Los_Angeles"),
    ("西雅圖", "America/Los_Angeles"),
    ("溫哥華", "America/Vancouver"),
    ("多倫多", "America/Toronto"),
    ("雪梨", "Australia/Sydney"),
    ("墨爾本", "Australia/Melbourne"),
    ("奧克蘭", "Pacific/Auckland"),
];

const WEEKDAYS: [&str; 7] = ["一", "二", "三", "四", "五", "六", "日"];

/// The place a query asks the time of, as typed.
fn place(query: &str) -> Option<&str> {
    let query = query.trim().trim_end_matches(['?', '？']).trim();
    let lower = query.to_lowercase();
    // The lowercase is as long as the query for the ASCII words looked for here.
    let cut = |start: usize, end: usize| (lower.len() == query.len()).then(|| query[start..end].trim());
    let place = if let Some(rest) = lower.strip_prefix("local time in ").or_else(|| lower.strip_prefix("time in ")) {
        cut(lower.len() - rest.len(), lower.len())?
    } else if let Some(rest) = lower.strip_suffix(" local time").or_else(|| lower.strip_suffix(" time")) {
        cut(0, rest.len())?
    } else {
        ["現在幾點", "幾點", "現在時間", "的時間", "時間"].iter().find_map(|end| query.strip_suffix(end))?.trim()
    };
    (!place.is_empty()).then_some(place)
}

/// The zone of `place`, and what it is called, from `zones` (zone.tab) and `countries`
/// (iso3166.tab): a Chinese name, a zone's city or a country with only the one zone.
fn zone(place: &str, zones: &str, countries: &str) -> Option<(String, String)> {
    if let Some((name, zone)) = CHINESE.iter().find(|(name, _)| *name == place) {
        return Some(((*zone).into(), (*name).into()));
    }
    if ["utc", "gmt"].contains(&place.to_lowercase().as_str()) {
        return Some(("UTC".into(), "UTC".into()));
    }
    let rows: Vec<(&str, &str)> = zones
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| {
            let mut columns = line.split('\t');
            Some((columns.next()?, columns.nth(1)?))
        })
        .collect();
    let wanted = place.replace(' ', "_");
    if let Some((_, zone)) = rows.iter().find(|(_, zone)| {
        zone.eq_ignore_ascii_case(&wanted) || zone.rsplit('/').next().is_some_and(|city| city.eq_ignore_ascii_case(&wanted))
    }) {
        let city = zone.rsplit('/').next().unwrap_or(zone).replace('_', " ");
        return Some(((*zone).into(), city));
    }
    let (code, country) = countries.lines().filter(|line| !line.starts_with('#')).find_map(|line| {
        let (code, name) = line.split_once('\t')?;
        name.eq_ignore_ascii_case(place).then_some((code, name))
    })?;
    let mut theirs = rows.iter().filter(|(of, _)| *of == code);
    match (theirs.next(), theirs.next()) {
        (Some((_, zone)), None) => Some(((*zone).into(), country.into())),
        _ => None,
    }
}

/// The time where the query asks, and the place, day and how far it is from here.
pub fn answer(query: &str) -> Option<(String, String)> {
    let place = place(query)?;
    let read = |name: &str| std::fs::read_to_string(format!("/usr/share/zoneinfo/{name}")).unwrap_or_default();
    let (zone, name) = zone(place, &read("zone.tab"), &read("iso3166.tab"))?;
    // An unknown name would be UTC, but every zone here comes from the system's tables.
    let there = glib::DateTime::now(&glib::TimeZone::new(Some(&zone))).ok()?;
    let here = glib::DateTime::now_local().ok()?;
    let minutes = there.utc_offset().as_minutes() - here.utc_offset().as_minutes();
    let apart = if minutes == 0 {
        "與這裡同時".to_string()
    } else {
        let hours = crate::calc::format(minutes.unsigned_abs() as f64 / 60.0);
        format!("比這裡{} {hours} 小時", if minutes > 0 { "快" } else { "慢" })
    };
    Some((
        format!("{:02}:{:02}", there.hour(), there.minute()),
        format!(
            "{name}，{}月{}日 星期{}，{apart}",
            there.month(),
            there.day_of_month(),
            WEEKDAYS[(there.day_of_week() as usize).clamp(1, 7) - 1]
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZONES: &str = "# comment\nFR\t+4852+00220\tEurope/Paris\nJP\t+353916+1394441\tAsia/Tokyo\n\
        US\t+404251-0740023\tAmerica/New_York\nUS\t+340308-1181434\tAmerica/Los_Angeles\n";
    const COUNTRIES: &str = "# comment\nFR\tFrance\nJP\tJapan\nUS\tUnited States\n";

    #[test]
    fn places_are_read_as_asked() {
        assert_eq!(place("time in Paris"), Some("Paris"));
        assert_eq!(place("Japan local time"), Some("Japan"));
        assert_eq!(place("new york time?"), Some("new york"));
        assert_eq!(place("東京時間"), Some("東京"));
        assert_eq!(place("巴黎現在幾點？"), Some("巴黎"));
        assert_eq!(place("time"), None);
        assert_eq!(place("paris"), None);
    }

    #[test]
    fn zones_come_from_the_tables() {
        let found = |place| zone(place, ZONES, COUNTRIES);
        assert_eq!(found("Paris"), Some(("Europe/Paris".into(), "Paris".into())));
        assert_eq!(found("new york"), Some(("America/New_York".into(), "New York".into())));
        assert_eq!(found("japan"), Some(("Asia/Tokyo".into(), "Japan".into())));
        assert_eq!(found("東京"), Some(("Asia/Tokyo".into(), "東京".into())));
        // More than one zone: no one time to give.
        assert_eq!(found("United States"), None);
        assert_eq!(found("what"), None);
    }
}
