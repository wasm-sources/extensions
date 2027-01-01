use std::collections::{BTreeMap, HashSet};
use suwayomi_source_api::{MangaRating, MangaTracker};

#[must_use]
pub fn comic_type_language(kind: &str) -> Option<&'static str> {
    match kind.trim().to_lowercase().as_str() {
        "manga" | "mangá" | "манга" | "مانجا" | "مانغا" | "มังงะ" => {
            Some("ja")
        }
        "manhwa" | "manwha" | "манхва" | "مانهوا" | "มังฮวา" => Some("ko"),
        "manhua" | "маньхуа" | "مانها" | "มังฮัว" => Some("zh"),
        _ => None,
    }
}

#[must_use]
pub fn country_language(code: &str) -> Option<&'static str> {
    match code.trim().to_lowercase().as_str() {
        "jp" => Some("ja"),
        "kr" => Some("ko"),
        "cn" => Some("zh"),
        "tw" => Some("zh-Hant"),
        _ => None,
    }
}

#[must_use]
pub fn to_manga_language<'a, I>(langs: I) -> Option<String>
where
    I: IntoIterator<Item = &'a str>,
{
    let mut seen = HashSet::new();
    let mut first: Option<&'a str> = None;
    for lang in langs {
        if seen.insert(lang) {
            if first.is_none() {
                first = Some(lang);
            } else {
                return Some("mul".to_owned());
            }
        }
    }
    first.map(str::to_owned)
}

#[must_use]
pub fn rating_from_scale(value: f64, max: f64, votes: Option<i32>) -> Option<MangaRating> {
    if !value.is_finite() || !max.is_finite() || max <= 0.0 {
        return None;
    }
    let scaled = (value * 100.0 / max).round().clamp(0.0, 100.0);
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "scaled is finite and clamped to 0.0..=100.0"
    )]
    let score = scaled as i32;
    Some(MangaRating::clamped(score, votes))
}

#[must_use]
pub fn chapter_number_string(number: f64) -> String {
    if !number.is_finite() {
        return "nan".to_owned();
    }
    #[expect(
        clippy::float_cmp,
        reason = "checking whether a finite f64 has an exact integer value"
    )]
    let is_whole = number == number.trunc();
    if is_whole && number.abs() < 1e15 {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "number is an exact integer within (-1e15, 1e15)"
        )]
        let whole = number as i64;
        whole.to_string()
    } else {
        number.to_string()
    }
}

struct ParsedUrl<'a> {
    host: String,
    segments: Vec<&'a str>,
    query: Option<&'a str>,
}

fn parse_http_url(raw: &str) -> Option<ParsedUrl<'_>> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))?;
    let rest = rest.split('#').next().unwrap_or(rest);
    let (before_query, query) = match rest.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (rest, None),
    };
    let (authority, path) = match before_query.split_once('/') {
        Some((a, p)) => (a, p),
        None => (before_query, ""),
    };
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = host_port
        .split_once(':')
        .map_or(host_port, |(h, _)| h)
        .to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    let host = host.strip_prefix("www.").unwrap_or(&host).to_owned();
    let segments = path.split('/').filter(|s| !s.is_empty()).collect();
    Some(ParsedUrl {
        host,
        segments,
        query,
    })
}

fn query_param<'a>(query: Option<&'a str>, key: &str) -> Option<&'a str> {
    let q = query?;
    for pair in q.split('&') {
        let (k, v) = pair.split_once('=')?;
        if k == key && !v.is_empty() {
            return Some(v);
        }
    }
    None
}

fn segment_after<'a>(url: &'a ParsedUrl<'a>, prefix: Option<&'static str>) -> Option<&'a str> {
    let first = url.segments.first().copied();
    match prefix {
        None => first,
        Some(expected) => {
            let head = first?;
            if head == expected {
                url.segments.get(1).copied()
            } else if head.strip_suffix(".html") == Some(expected) {
                query_param(url.query, "id")
            } else {
                None
            }
        }
    }
    .filter(|s| !s.is_empty())
}

fn numeric_id(segment: &str) -> Option<String> {
    if !segment.is_empty() && segment.bytes().all(|b| b.is_ascii_digit()) {
        Some(segment.to_owned())
    } else {
        None
    }
}

fn mangaupdates_id(segment: &str) -> Option<String> {
    if segment.is_empty() || segment.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    u64::from_str_radix(segment, 36).ok().map(|v| v.to_string())
}

fn shikimori_id(segment: &str) -> Option<String> {
    let rest = segment.trim_start_matches(|c: char| c.is_ascii_lowercase());
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        None
    } else {
        Some(digits)
    }
}

fn single_tracker_id<F>(
    urls: &[ParsedUrl<'_>],
    hosts: &[&str],
    prefix: Option<&'static str>,
    transform: F,
) -> Option<String>
where
    F: Fn(&str) -> Option<String>,
{
    let mut found: Option<String> = None;
    for url in urls {
        if !hosts.contains(&url.host.as_str()) {
            continue;
        }
        let Some(seg) = segment_after(url, prefix) else {
            continue;
        };
        let Some(id) = transform(seg) else {
            continue;
        };
        match &found {
            None => found = Some(id),
            Some(prev) if prev == &id => {}
            Some(_) => return None,
        }
    }
    found
}

type TrackerSpec = (
    MangaTracker,
    &'static [&'static str],
    Option<&'static str>,
    fn(&str) -> Option<String>,
);

#[must_use]
pub fn parse_trackers<'a, I>(raw_urls: I) -> BTreeMap<MangaTracker, String>
where
    I: IntoIterator<Item = &'a str>,
{
    let urls: Vec<ParsedUrl<'a>> = raw_urls.into_iter().filter_map(parse_http_url).collect();
    let mut out = BTreeMap::new();
    let identity = |s: &str| Some(s.to_owned());

    let specs: [TrackerSpec; 11] = [
        (
            MangaTracker::AniList,
            &["anilist.co"],
            Some("manga"),
            numeric_id,
        ),
        (
            MangaTracker::Bangumi,
            &["bgm.tv", "bangumi.tv", "chii.in"],
            Some("subject"),
            numeric_id,
        ),
        (
            MangaTracker::Comick,
            &["comick.dev", "comick.io"],
            Some("comic"),
            identity,
        ),
        (MangaTracker::Hikka, &["hikka.io"], Some("manga"), identity),
        (
            MangaTracker::Kitsu,
            &["kitsu.app", "kitsu.io"],
            Some("manga"),
            numeric_id,
        ),
        (
            MangaTracker::MangaBaka,
            &["mangabaka.org", "mangabaka.dev"],
            None,
            numeric_id,
        ),
        (
            MangaTracker::MangaUpdates,
            &["mangaupdates.com"],
            Some("series"),
            mangaupdates_id,
        ),
        (
            MangaTracker::MyAnimeList,
            &["myanimelist.net"],
            Some("manga"),
            numeric_id,
        ),
        (
            MangaTracker::Shikimori,
            &["shikimori.one", "shikimori.io", "shikimori.me"],
            Some("mangas"),
            shikimori_id,
        ),
        (
            MangaTracker::AnimePlanet,
            &["anime-planet.com"],
            Some("manga"),
            identity,
        ),
        (
            MangaTracker::NovelUpdates,
            &["novelupdates.com"],
            Some("series"),
            identity,
        ),
    ];

    for (tracker, hosts, prefix, transform) in specs {
        if let Some(id) = single_tracker_id(&urls, hosts, prefix, transform) {
            out.insert(tracker, id);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_comic_types_and_countries() {
        assert_eq!(comic_type_language("Manhwa"), Some("ko"));
        assert_eq!(comic_type_language("Манга"), Some("ja"));
        assert_eq!(comic_type_language("Manhua"), Some("zh"));
        assert_eq!(comic_type_language("Novel"), None);
        assert_eq!(country_language("TW"), Some("zh-Hant"));
        assert_eq!(to_manga_language(["en", "en"]), Some("en".to_owned()));
        assert_eq!(to_manga_language(["en", "ja"]), Some("mul".to_owned()));
    }

    #[test]
    fn scales_ratings_and_formats_numbers() {
        assert_eq!(
            rating_from_scale(4.5, 5.0, Some(12)),
            Some(MangaRating {
                score: 90,
                votes: Some(12),
            })
        );
        assert_eq!(chapter_number_string(12.0), "12");
        assert_eq!(chapter_number_string(12.5), "12.5");
        assert_eq!(chapter_number_string(f64::NAN), "nan");
    }

    #[test]
    fn parses_tracker_urls() {
        let trackers = parse_trackers([
            "https://anilist.co/manga/30013/ONE-PIECE",
            "https://www.mangaupdates.com/series.html?id=9dvc1hr",
            "https://shikimori.one/mangas/z126287-chainsaw-man",
            "https://comick.io/comic/solo-leveling",
        ]);
        assert_eq!(
            trackers.get(&MangaTracker::AniList).map(String::as_str),
            Some("30013")
        );
        assert_eq!(
            trackers
                .get(&MangaTracker::MangaUpdates)
                .map(String::as_str),
            Some("20429731215")
        );
        assert_eq!(
            trackers.get(&MangaTracker::Shikimori).map(String::as_str),
            Some("126287")
        );
        assert_eq!(
            trackers.get(&MangaTracker::Comick).map(String::as_str),
            Some("solo-leveling")
        );
    }
}
