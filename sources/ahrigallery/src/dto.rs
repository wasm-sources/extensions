use std::collections::HashMap;

use chrono::NaiveDateTime;
use ext_common::api::{SChapter, SManga, UpdateStrategy};
use serde::Deserialize;

use crate::markdown::MarkdownDescription;

const GENRE_TYPES: &[&str] = &["female", "male", "mixed", "other"];
const DATE_FORMAT: &str = "%Y-%m-%d %H:%M:%S";

#[derive(Deserialize)]
pub(crate) struct ComicData {
    title: String,
    title_jp: Option<String>,
    num_fav: Option<String>,
    score: Option<String>,
    turnout: Option<String>,
    post_date: Option<String>,
    imgs: Vec<ComicImage>,
    tags: Vec<Tag>,
    category: Vec<Name>,
    language: Vec<Name>,
}

#[derive(Deserialize)]
pub(crate) struct ComicImage {}

#[derive(Deserialize)]
pub(crate) struct Tag {
    #[serde(rename = "type")]
    kind: String,
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct Name {
    name: String,
}

#[derive(Deserialize)]
pub(crate) struct ReaderImage {
    pub sort: String,
    extension: String,
}

impl ReaderImage {
    #[must_use]
    pub(crate) fn file_extension(&self) -> String {
        let lower = self.extension.to_lowercase();
        match lower.as_str() {
            "gif" | "webp" | "avif" => lower,
            _ => "jpg".to_owned(),
        }
    }
}

impl ComicData {
    fn title(&self) -> String {
        unescape_entities(self.title_jp.as_deref().unwrap_or(&self.title))
    }

    fn tag_names(&self) -> HashMap<String, Vec<String>> {
        let mut grouped: HashMap<String, Vec<String>> = HashMap::new();
        for tag in &self.tags {
            let names = grouped.entry(tag.kind.clone()).or_default();
            if !names.contains(&tag.name) {
                names.push(tag.name.clone());
            }
        }
        grouped
    }

    pub(crate) fn to_smanga(&self, manga: &mut SManga, cover: Option<String>, lang: &str) {
        let tag_names = self.tag_names();
        let votes = self
            .turnout
            .as_deref()
            .and_then(|turnout| turnout.parse::<i64>().ok())
            .unwrap_or(0);
        manga.title = Some(self.title());
        manga.artist = tag_names.get("artist").map(|names| names.join(", "));
        manga.author = tag_names
            .get("group")
            .or_else(|| tag_names.get("artist"))
            .map(|names| names.join(", "));
        let genre = self
            .category
            .iter()
            .map(|category| category.name.clone())
            .chain(
                GENRE_TYPES
                    .iter()
                    .filter_map(|kind| tag_names.get(*kind))
                    .flatten()
                    .cloned(),
            )
            .collect::<Vec<_>>();
        manga.genre = (!genre.is_empty()).then(|| genre.join(", "));
        manga.description = self.description(&tag_names, votes);
        manga.stats = ext_common::api::MangaStats {
            likes: self
                .num_fav
                .as_deref()
                .and_then(|value| value.parse::<i64>().ok()),
            ..Default::default()
        };
        let score = self
            .score
            .as_deref()
            .and_then(|score| score.parse::<f64>().ok())
            .filter(|_| votes > 0);
        manga.rating = score.and_then(|value| {
            ext_common::metadata::rating_from_scale(value, 10.0, i32::try_from(votes).ok())
        });
        if lang == "all" {
            manga.language = ext_common::metadata::to_manga_language(
                self.language
                    .iter()
                    .filter_map(|entry| language_tag(&entry.name)),
            );
        }
        let mut extra_info = Vec::new();
        if let Some(parodies) = tag_names.get("parody").filter(|values| !values.is_empty()) {
            extra_info.push(ext_common::api::ExtraInfo {
                label: "Parodies".to_owned(),
                value: parodies.join(", "),
            });
        }
        if let Some(characters) = tag_names
            .get("character")
            .filter(|values| !values.is_empty())
        {
            extra_info.push(ext_common::api::ExtraInfo {
                label: "Characters".to_owned(),
                value: characters.join(", "),
            });
        }
        manga.extra_info = extra_info;
        manga.alt_titles = self
            .title_jp
            .as_ref()
            .map_or_default(|_| vec![unescape_entities(&self.title)]);
        manga.thumbnail_url = cover;
        manga.status = 2;
        manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
    }

    fn description(&self, tag_names: &HashMap<String, Vec<String>>, votes: i64) -> Option<String> {
        let score = self
            .score
            .as_deref()
            .and_then(|score| score.parse::<f64>().ok())
            .filter(|_| votes > 0);
        let pages = format!("{} pages", self.imgs.len());
        let language = self.language.first().map(|language| language.name.as_str());
        let alt_titles = self
            .title_jp
            .as_ref()
            .map(|_| vec![unescape_entities(&self.title)]);
        let mut builder = MarkdownDescription::default();
        builder.rating(score, Some(votes));
        builder.info(&[language, Some(&pages)]);
        builder.field("Favorites", self.num_fav.as_deref());
        builder.field_values(
            "Parodies",
            tag_names.get("parody").map_or(&[], Vec::as_slice),
        );
        builder.field_values(
            "Characters",
            tag_names.get("character").map_or(&[], Vec::as_slice),
        );
        builder.alt_titles(alt_titles.as_deref().unwrap_or(&[]));
        builder.build()
    }

    pub(crate) fn to_chapter(&self, url: String) -> SChapter {
        SChapter {
            url,
            name: "Gallery".to_owned(),
            chapter_number: -1.0,
            date_upload: self.post_date.as_deref().map_or(0, parse_post_date),
            scanlator: None,
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }
}

fn parse_post_date(raw: &str) -> i64 {
    NaiveDateTime::parse_from_str(raw.trim(), DATE_FORMAT)
        .map_or(0, |date| date.and_utc().timestamp_millis())
}

pub(crate) fn unescape_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        let tail = &rest[index..];
        let Some(end) = tail.find(';') else {
            out.push_str(tail);
            return out;
        };
        if let Some(decoded) = decode_entity(&tail[1..end]) {
            out.push(decoded);
            rest = &tail[end + 1..];
        } else {
            out.push('&');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

fn decode_entity(entity: &str) -> Option<char> {
    if let Some(number) = entity.strip_prefix('#') {
        let code = if let Some(hex) = number.strip_prefix(['x', 'X']) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            number.parse::<u32>().ok()?
        };
        return char::from_u32(code);
    }
    let ch = match entity {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "ndash" => '–',
        "mdash" => '—',
        "hellip" => '…',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        _ => return None,
    };
    Some(ch)
}

fn language_tag(name: &str) -> Option<&'static str> {
    match name.trim().to_lowercase().as_str() {
        "english" => Some("en"),
        "japanese" => Some("ja"),
        "chinese" | "中文" => Some("zh"),
        "korean" => Some("ko"),
        "spanish" => Some("es"),
        "french" => Some("fr"),
        "german" => Some("de"),
        "italian" => Some("it"),
        "portuguese" => Some("pt"),
        "russian" => Some("ru"),
        "indonesian" => Some("id"),
        "thai" => Some("th"),
        "vietnamese" => Some("vi"),
        "arabic" => Some("ar"),
        "turkish" => Some("tr"),
        "polish" => Some("pl"),
        "dutch" => Some("nl"),
        "tagalog" | "filipino" => Some("fil"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_post_date, unescape_entities};

    #[test]
    fn entities_are_decoded() {
        assert_eq!(unescape_entities("a &amp; b"), "a & b");
        assert_eq!(unescape_entities("caf&#233;"), "café");
        assert_eq!(
            unescape_entities("raw & unknown; text"),
            "raw & unknown; text"
        );
    }

    #[test]
    fn post_dates_are_utc() {
        assert_eq!(parse_post_date("2024-02-20 08:17:00"), 1_708_417_020_000);
        assert_eq!(parse_post_date("nope"), 0);
    }
}
