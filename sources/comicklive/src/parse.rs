use chrono::DateTime;
use ext_common::api::{Page, SChapter, SManga, UpdateStrategy};
use serde_json::{Map, Value};

use crate::description::clean;
use crate::dto::{BrowseComic, ChapterDto, ComicData, Label, PageListData};

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_PUBLISHING_FINISHED: i32 = 4;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

pub fn browse(comic: BrowseComic) -> SManga {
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
    }
}

pub fn details(data: ComicData) -> SManga {
    let titles = titles(data.md_titles.as_ref());
    let genre = genres(&data);
    let text = description(&data.desc, &titles);
    SManga {
        url: data.slug,
        title: Some(data.title),
        thumbnail_url: Some(data.default_thumbnail),
        author: Some(join_names(&data.authors)),
        artist: Some(join_names(&data.artists)),
        description: Some(text),
        genre: Some(genre),
        status: status(data.status, data.translation_completed),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
    }
}

pub fn chapter(slug: &str, chapter: &ChapterDto) -> SChapter {
    SChapter {
        url: format!(
            "/comic/{slug}/{}-chapter-{}-{}",
            chapter.hid, chapter.chap, chapter.lang
        ),
        name: chapter_name(chapter),
        chapter_number: -1.0,
        scanlator: (!chapter.group_name.is_empty()).then(|| chapter.group_name.join(", ")),
        date_upload: parse_date(&chapter.created_at),
        memo: Map::new(),
    }
}

pub fn pages(data: PageListData) -> Vec<Page> {
    data.chapter
        .images
        .into_iter()
        .enumerate()
        .map(|(index, image)| Page {
            index: i32::try_from(index).unwrap_or(i32::MAX),
            url: String::new(),
            image_url: Some(image.url),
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
    match data.country.as_str() {
        "jp" => genres.push("Manga".to_owned()),
        "cn" => genres.push("Manhua".to_owned()),
        "ko" => genres.push("Manhwa".to_owned()),
        _ => {}
    }
    match data.content_rating.as_str() {
        "suggestive" => genres.push("Content Rating: Suggestive".to_owned()),
        "erotica" => genres.push("Content Rating: Erotica".to_owned()),
        _ => {}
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

fn description(desc: &str, titles: &[String]) -> String {
    let mut text = clean(desc);
    if !titles.is_empty() {
        text.push_str("\n\n Alternative Titles: \n");
        for title in titles {
            text.push_str("- ");
            text.push_str(title.trim());
            text.push('\n');
        }
    }
    text.trim().to_owned()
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
