use std::collections::HashSet;

use chrono::DateTime;
use ext_common::api::{
    ChapterStats, ContentAccess, ContentRating, ExtraInfo, MangaStats, MangasPage, SChapter,
    SManga, SourceError,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use serde::de::{Deserializer, MapAccess, Visitor};
use url::Url;

use crate::BASE_URL;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CatalogDto {
    items: Vec<MangaDto>,
    has_more: bool,
}

impl CatalogDto {
    pub(crate) fn into_mangas_page(self) -> MangasPage {
        MangasPage {
            mangas: self.items.into_iter().map(MangaDto::into_smanga).collect(),
            has_next_page: self.has_more,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdatesDto {
    updates: Vec<UpdateDto>,
    has_more: bool,
}

impl UpdatesDto {
    pub(crate) fn into_mangas_page(self) -> MangasPage {
        let mut seen = HashSet::new();
        let mangas = self
            .updates
            .into_iter()
            .map(|update| update.manga.into_smanga())
            .filter(|manga| seen.insert(manga.url.clone()))
            .collect();
        MangasPage {
            mangas,
            has_next_page: self.has_more,
        }
    }
}

#[derive(Deserialize)]
struct UpdateDto {
    manga: MangaDto,
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    slug: String,
    title: String,
    poster: Option<String>,
}

impl MangaDto {
    pub(crate) fn into_smanga(self) -> SManga {
        SManga {
            url: self.slug,
            title: Some(self.title),
            thumbnail_url: self.poster,
            ..SManga::default()
        }
    }
}

fn deserialize_ordered_map<'de, D>(deserializer: D) -> Result<Vec<(String, String)>, D::Error>
where
    D: Deserializer<'de>,
{
    struct OrderedMapVisitor;

    impl<'de> Visitor<'de> for OrderedMapVisitor {
        type Value = Vec<(String, String)>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a map of strings")
        }

        fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
        where
            A: MapAccess<'de>,
        {
            let mut entries = Vec::new();
            while let Some((key, value)) = map.next_entry::<String, String>()? {
                entries.push((key, value));
            }
            Ok(entries)
        }
    }

    deserializer.deserialize_map(OrderedMapVisitor)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DetailsDto {
    slug: String,
    title: String,
    alt_names: Vec<String>,
    artist: String,
    author: String,
    status: String,
    age_rating: String,
    ratings_card_rating_recent: f64,
    ratings_card_votes_by_score: Vec<i32>,
    description: Option<String>,
    #[serde(deserialize_with = "deserialize_ordered_map")]
    genre_labels: Vec<(String, String)>,
    publisher: String,
    chapters: Vec<ChapterDto>,
}

impl DetailsDto {
    pub(crate) fn to_smanga(&self, doc: &Html) -> Result<SManga, SourceError> {
        let type_sel = selector("a[href^=\"/manga?type=\"]")?;
        let img_sel = selector("img[fetchpriority=high]")?;
        let year_sel = selector("a[href^=\"/manga?year=\"]")?;

        let kind_link = doc
            .select(&type_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga type".to_owned()))?;
        let type_href = kind_link.attr("href").unwrap_or_default();
        let type_param = type_href.split_once('=').map_or("", |(_, value)| value);

        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        let thumbnail_url = doc
            .select(&img_sel)
            .next_back()
            .and_then(|img| img.attr("src"))
            .and_then(|src| base.join(src).ok())
            .map(String::from);

        let votes: i32 = self.ratings_card_votes_by_score.iter().sum();
        let rating = if votes > 0 {
            rating_from_scale(self.ratings_card_rating_recent, 10.0, Some(votes))
        } else {
            None
        };

        let mut desc = MarkdownDescription::default();
        if let Some(text) = self.description.as_deref() {
            desc.description_text(text);
        }

        let mut genres = Vec::with_capacity(self.genre_labels.len() + 1);
        genres.push(jsoup_text(kind_link));
        for (_, label) in &self.genre_labels {
            genres.push(label.clone());
        }

        let mut extra_info = Vec::new();
        if let Some(year) = doc
            .select(&year_sel)
            .next()
            .map(jsoup_text)
            .filter(|value| !value.is_empty())
        {
            extra_info.push(ExtraInfo {
                label: "سنة الإصدار".to_owned(),
                value: year,
            });
        }
        if !self.publisher.trim().is_empty() {
            extra_info.push(ExtraInfo {
                label: "الناشر".to_owned(),
                value: self.publisher.clone(),
            });
        }

        let stats = MangaStats {
            views: doc_stat(doc, "المشاهدات")?,
            likes: doc_stat(doc, "الإعجابات")?,
            followers: doc_stat(doc, "المفضلة")?,
        };

        Ok(SManga {
            url: self.slug.clone(),
            title: Some(self.title.clone()),
            alt_titles: self.alt_names.clone(),
            thumbnail_url,
            artist: non_empty(&self.artist),
            author: non_empty(&self.author),
            status: map_status(&self.status),
            original_language: comic_type_language(type_param).map(str::to_owned),
            content_rating: Some(map_age_rating(&self.age_rating)),
            rating,
            description: desc.build(),
            genres,
            extra_info,
            stats,
            initialized: true,
            ..SManga::default()
        })
    }

    pub(crate) fn to_schapters(&self) -> Result<Vec<SChapter>, SourceError> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for chapter in &self.chapters {
            let built = chapter.to_schapter(&self.slug)?;
            if seen.insert(built.url.clone()) {
                out.push(built);
            }
        }
        Ok(out)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterDto {
    number: f64,
    title: Option<String>,
    created_at: String,
    likes: i64,
    translator: Option<String>,
    team: Option<TeamDto>,
    is_locked: bool,
    locked_until: Option<String>,
}

impl ChapterDto {
    fn to_schapter(&self, slug: &str) -> Result<SChapter, SourceError> {
        let chapter_str = chapter_number_string(self.number);
        let mut url = format!("{slug}/chapter/{chapter_str}");
        if let Some(team) = &self.team {
            url.push_str("?team=");
            url.push_str(&team.slug);
        }
        let mut name = format!("الفصل {chapter_str}");
        if let Some(title) = &self.title {
            name.push_str(": ");
            name.push_str(title);
        }
        let mut scanlators = Vec::new();
        if let Some(team) = &self.team {
            scanlators.push(team.name.clone());
        }
        if let Some(translator) = &self.translator
            && !scanlators.contains(translator)
        {
            scanlators.push(translator.clone());
        }
        let date_upload = parse_instant_ms(&self.created_at)?;
        let content_access = if !self.is_locked {
            ContentAccess::Open
        } else if let Some(until) = &self.locked_until {
            ContentAccess::Scheduled {
                unlock_at_ms: parse_instant_ms(until)?,
            }
        } else {
            ContentAccess::Locked
        };
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter::chapter_number is f32 matching upstream"
        )]
        let chapter_number = self.number as f32;
        Ok(SChapter {
            url,
            name,
            chapter_number,
            number: Some(chapter_str),
            scanlators,
            date_upload,
            content_access,
            stats: ChapterStats {
                views: None,
                likes: Some(self.likes),
            },
            ..SChapter::default()
        })
    }
}

#[derive(Deserialize)]
struct TeamDto {
    name: String,
    slug: String,
}

#[derive(Deserialize)]
pub(crate) struct ReaderDto {
    pub chapter: ReaderChapterDto,
}

#[derive(Deserialize)]
pub(crate) struct ReaderChapterDto {
    pub pages: Vec<String>,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn doc_stat(doc: &Html, label: &str) -> Result<Option<i64>, SourceError> {
    let p_sel = selector("p")?;
    let prefix = format!("{label}:");
    for element in doc.select(&p_sel) {
        if own_text(element).starts_with(&prefix) {
            let full = jsoup_text(element);
            if let Some((_, rest)) = full.split_once(": ") {
                return Ok(parse_count(rest));
            }
        }
    }
    Ok(None)
}

fn parse_count(raw: &str) -> Option<i64> {
    let cleaned = raw.trim().replace([',', ' ', '\u{00A0}'], "");
    if cleaned.is_empty() {
        return None;
    }
    let last = cleaned.chars().next_back()?;
    let (number_part, multiplier) = match last.to_ascii_lowercase() {
        'k' => (&cleaned[..cleaned.len() - 1], 1_000.0),
        'm' => (&cleaned[..cleaned.len() - 1], 1_000_000.0),
        'b' => (&cleaned[..cleaned.len() - 1], 1_000_000_000.0),
        _ => (cleaned.as_str(), 1.0),
    };
    let parsed: f64 = number_part.parse().ok()?;
    if !parsed.is_finite() {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "parsed count is finite and non-overflowing"
    )]
    Some((parsed * multiplier).round() as i64)
}

fn parse_instant_ms(raw: &str) -> Result<i64, SourceError> {
    DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.timestamp_millis())
        .map_err(|error| SourceError::Other(format!("invalid instant {raw}: {error}")))
}

fn non_empty(value: &str) -> Option<String> {
    if value.is_empty() {
        None
    } else {
        Some(value.to_owned())
    }
}

fn map_status(status: &str) -> i32 {
    match status {
        "Ongoing" => STATUS_ONGOING,
        "Completed" => STATUS_COMPLETED,
        "Hiatus" => STATUS_ON_HIATUS,
        "Cancelled" => STATUS_CANCELLED,
        _ => STATUS_UNKNOWN,
    }
}

fn map_age_rating(rating: &str) -> ContentRating {
    match rating {
        "For all" => ContentRating::Everyone,
        "12+" | "13+" | "15+" => ContentRating::Teen,
        "16+" => ContentRating::Mature,
        _ => ContentRating::Adults,
    }
}
