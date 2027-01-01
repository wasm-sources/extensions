use chrono::DateTime;
use ext_common::api::{Page, SChapter, SManga, UpdateStrategy};
use ext_common::markdown::MarkdownDescription;
use serde_json::{Map, Value};

use crate::dto::{BrowseComic, ChapterDto, ComicData, Label, PageListData};

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_PUBLISHING_FINISHED: i32 = 4;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

pub(crate) fn browse(comic: BrowseComic) -> SManga {
    SManga {
        url: comic.slug,
        title: Some(comic.title),
        thumbnail_url: Some(comic.default_thumbnail),
        author: None,
        artist: None,
        description: None,
        genre: None,
        status: STATUS_UNKNOWN,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

pub(crate) fn details(data: ComicData, base_url: &str) -> SManga {
    let titles = titles(data.md_titles.as_ref());
    let genre = genres(&data);
    let author = join_names(&data.authors);
    let artist = join_names(&data.artists);
    let text = build_description(&data, &titles, base_url);
    SManga {
        url: data.slug,
        title: Some(data.title),
        thumbnail_url: data.default_thumbnail,
        author: (!author.is_empty()).then_some(author),
        artist: (!artist.is_empty()).then_some(artist),
        description: text,
        genre: (!genre.is_empty()).then_some(genre),
        status: status(data.status, data.translation_completed),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    }
}

pub(crate) fn chapter(slug: &str, chapter: &ChapterDto) -> SChapter {
    SChapter {
        url: format!(
            "/comic/{slug}/{}-chapter-{}-{}",
            chapter.hid, chapter.chap, chapter.lang
        ),
        name: chapter_name(chapter),
        chapter_number: chapter.chap.parse::<f32>().unwrap_or(-1.0),
        scanlator: (!chapter.group_name.is_empty()).then(|| chapter.group_name.join(", ")),
        date_upload: parse_date(&chapter.created_at),
        memo: Map::new(),
        ..Default::default()
    }
}

pub(crate) fn pages(data: PageListData) -> Vec<Page> {
    data.chapter
        .images
        .into_iter()
        .enumerate()
        .map(|(index, image)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(image.url),
            music_key: None,
        })
        .collect()
}

fn join_names(names: &[Label]) -> String {
    names
        .iter()
        .map(|label| label.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn status(status: i32, translation_completed: bool) -> i32 {
    match status {
        1 => STATUS_ONGOING,
        2 if translation_completed => STATUS_COMPLETED,
        2 => STATUS_PUBLISHING_FINISHED,
        3 => STATUS_CANCELLED,
        4 => STATUS_ON_HIATUS,
        _ => STATUS_UNKNOWN,
    }
}

fn genres(data: &ComicData) -> String {
    let mut genres: Vec<String> = Vec::new();
    match data.country.as_deref().map(str::to_lowercase).as_deref() {
        Some("jp") => genres.push("Manga".to_owned()),
        Some("cn") => genres.push("Manhua".to_owned()),
        Some("kr") => genres.push("Manhwa".to_owned()),
        _ => {}
    }
    match data.content_rating.as_deref() {
        Some("suggestive") => genres.push("Content Rating: Suggestive".to_owned()),
        Some("erotica") => genres.push("Content Rating: Erotica".to_owned()),
        _ => {}
    }
    if let Some(demo) = data.demographic.as_deref().filter(|d| !d.is_empty()) {
        let mut chars = demo.chars();
        if let Some(first) = chars.next() {
            genres.push(format!("{}{}", first.to_uppercase(), chars.as_str()));
        }
    }
    genres.extend(
        data.md_comic_md_genres
            .iter()
            .map(|entry| entry.md_genres.name.clone()),
    );
    genres.join(", ")
}

fn titles(value: Option<&Value>) -> Vec<String> {
    let items: Vec<&Value> = match value {
        Some(Value::Array(items)) => items.iter().collect(),
        Some(Value::Object(map)) => map.values().collect(),
        _ => Vec::new(),
    };
    items
        .into_iter()
        .filter_map(|item| item.get("title")?.as_str().map(str::to_owned))
        .collect()
}

fn json_str(value: Option<&Value>, key: &str) -> Option<String> {
    value?
        .as_object()?
        .get(key)?
        .as_str()
        .map(str::to_owned)
        .filter(|s| !s.is_empty())
}

fn build_description(data: &ComicData, alt_titles: &[String], base_url: &str) -> Option<String> {
    let mut md = MarkdownDescription::default();
    let mut stats_parts = Vec::new();
    if data.rating_count > 0
        && let Some(score) = data.rating.as_deref().and_then(|r| r.parse::<f64>().ok())
    {
        let normalized = (score / 2.0).clamp(0.0, 5.0);
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "Preserve the upstream numeric rounding and conversion rules"
        )]
        let filled = normalized.round() as usize;
        let empty = 5usize.saturating_sub(filled);
        stats_parts.push(format!(
            "{}{} {score} ({})",
            "★".repeat(filled),
            "☆".repeat(empty),
            data.rating_count
        ));
    }
    stats_parts.push(format!("🔖 {}", data.followers));
    md.info(&stats_parts.join(" · "));

    if let Some(html) = data.description_html.as_deref() {
        md.description_html(html, base_url, false);
    }
    md.alt_titles(alt_titles, "Alternative Titles");

    let mut has_extra = false;
    let year_str = data.year.filter(|&y| y > 0).map(|y| y.to_string());
    let publishers: Vec<String> = data.manga_updates.as_ref().map_or_default(|mu| {
        mu.publishers
            .iter()
            .map(|p| p.publisher.title.clone())
            .collect()
    });
    let pub_str = (!publishers.is_empty()).then(|| publishers.join(", "));
    let anime_start = json_str(data.anime.as_ref(), "start");
    let anime_end = json_str(data.anime.as_ref(), "end");
    if year_str.is_some() || pub_str.is_some() || anime_start.is_some() || anime_end.is_some() {
        md.separator();
        md.field("Published", year_str.as_deref());
        md.field("Publishers", pub_str.as_deref());
        md.field("Anime start", anime_start.as_deref());
        md.field("Anime end", anime_end.as_deref());
        has_extra = true;
    }

    let mu_id = json_str(data.links.as_ref(), "mu").filter(|id| id.len() == 7);
    let ext_links: Vec<(String, String)> = [
        ("Official English", json_str(data.links.as_ref(), "engtl")),
        ("Raw", json_str(data.links.as_ref(), "raw")),
        (
            "AniList",
            json_str(data.links.as_ref(), "al").map(|id| format!("https://anilist.co/manga/{id}")),
        ),
        (
            "MyAnimeList",
            json_str(data.links.as_ref(), "mal")
                .map(|id| format!("https://myanimelist.net/manga/{id}")),
        ),
        (
            "MangaUpdates",
            mu_id.map(|id| format!("https://www.mangaupdates.com/series/{id}")),
        ),
        (
            "Kitsu",
            json_str(data.links.as_ref(), "kt").map(|id| format!("https://kitsu.app/manga/{id}")),
        ),
        (
            "Anime-Planet",
            json_str(data.links.as_ref(), "ap")
                .map(|id| format!("https://www.anime-planet.com/manga/{id}")),
        ),
        (
            "NovelUpdates",
            json_str(data.links.as_ref(), "nu")
                .map(|id| format!("https://www.novelupdates.com/series/{id}")),
        ),
        (
            "BookWalker",
            json_str(data.links.as_ref(), "bw").map(|id| format!("https://bookwalker.jp/{id}")),
        ),
        ("Amazon", json_str(data.links.as_ref(), "amz")),
        ("CDJapan", json_str(data.links.as_ref(), "cdj")),
        ("eBookJapan", json_str(data.links.as_ref(), "ebj")),
    ]
    .into_iter()
    .filter_map(|(name, url)| url.map(|u| (name.to_owned(), u)))
    .collect();
    if !ext_links.is_empty() {
        if !has_extra {
            md.separator();
        }
        md.links(&ext_links, "Links");
    }
    md.build()
}

fn chapter_name(chapter: &ChapterDto) -> String {
    let mut name = String::new();
    if let Some(vol) = chapter.vol.as_deref().filter(|vol| !vol.trim().is_empty()) {
        name.push_str("Vol. ");
        name.push_str(vol);
        name.push(' ');
    }
    name.push_str("Ch. ");
    name.push_str(&chapter.chap);
    if let Some(title) = chapter
        .title
        .as_deref()
        .filter(|title| !title.trim().is_empty())
    {
        name.push_str(": ");
        name.push_str(title);
    }
    name
}

fn parse_date(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::parse_date;

    #[test]
    fn upload_dates_are_epoch_milliseconds() {
        assert_eq!(parse_date("1970-01-01T00:00:01.500Z"), 1500);
        assert_eq!(parse_date("1970-01-01T01:00:00+01:00"), 0);
        assert_eq!(parse_date("not a date"), 0);
    }
}
