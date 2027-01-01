use chrono::DateTime;
use ext_common::api::{ContentRating, ExternalLink, ExtraInfo, SChapter, SManga};
use ext_common::metadata::{comic_type_language, parse_trackers, rating_from_scale};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::description::Description;

#[derive(Deserialize)]
pub(crate) struct DataDto<T> {
    pub data: T,
}

#[derive(Deserialize)]
pub(crate) struct SearchData {
    pub items: Vec<MangaItem>,
    pub pagination: Pagination,
}

#[derive(Deserialize)]
pub(crate) struct MangaItem {
    pub id: String,
    pub name: String,
    pub cover: Option<String>,
    pub slug: String,
}

#[derive(Deserialize)]
pub(crate) struct Pagination {
    pub has_next: bool,
}

#[derive(Deserialize)]
pub(crate) struct ChapterData {
    pub chapters: Vec<ChapterItem>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterItem {
    pub slug: String,
    pub name: String,
    pub updated_at: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct GenreData {
    pub items: Vec<GenreItem>,
}

#[derive(Deserialize)]
pub(crate) struct GenreItem {
    pub name: String,
    pub slug: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaPage {
    pub page_props: MangaPageProps,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MangaPageProps {
    pub initial_manga: Option<InitialManga>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterPage {
    pub page_props: ChapterPageProps,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterPageProps {
    pub initial_chapter: Option<InitialChapter>,
}

#[derive(Deserialize)]
pub(crate) struct InitialChapter {
    #[serde(default)]
    pub images: Vec<String>,
    #[serde(default)]
    pub pages: Vec<ChapterPageItem>,
}

#[derive(Deserialize)]
pub(crate) struct ChapterPageItem {
    pub url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitialManga {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub cover: Option<String>,
    pub summary: Option<String>,
    pub status: Option<String>,
    pub rating: Option<f64>,
    pub ratings_count: Option<i64>,
    pub release_date: Option<String>,
    pub content_rating: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<Entity>,
    pub authors: Option<Vec<Entity>>,
    pub artists: Option<Vec<Entity>>,
    pub demographics: Option<Vec<Entity>>,
    pub formats: Option<Vec<Entity>>,
    pub genres: Option<Vec<Entity>>,
    pub tags: Option<Vec<Entity>>,
    pub alt_names: Option<Vec<Entity>>,
    pub trackers: Option<Vec<Tracker>>,
}

#[derive(Deserialize)]
pub struct Entity {
    pub name: String,
}

#[derive(Deserialize)]
pub struct Tracker {
    pub slug: String,
    pub url: String,
}

impl MangaItem {
    #[must_use]
    pub(crate) fn to_manga(&self) -> SManga {
        SManga {
            url: format!("/{}", self.slug),
            title: Some(self.name.clone()),
            thumbnail_url: self.cover.clone(),
            memo: memo(&self.id),
            ..SManga::default()
        }
    }
}

impl ChapterItem {
    #[must_use]
    pub(crate) fn to_chapter(&self, manga_slug: &str) -> SChapter {
        SChapter {
            url: format!("/{manga_slug}/{}", self.slug),
            name: self.name.clone(),
            date_upload: self.updated_at.as_deref().map_or(0, parse_instant),
            ..SChapter::default()
        }
    }
}

impl InitialManga {
    #[must_use]
    pub fn to_manga(&self, include_tags: bool, manga_url: &str) -> SManga {
        let votes = self
            .ratings_count
            .filter(|count| *count > 0)
            .and_then(|count| i32::try_from(count).ok());
        let rating = self
            .rating
            .filter(|_| self.ratings_count.unwrap_or(0) > 0)
            .and_then(|value| rating_from_scale(value, 5.0, votes));
        let original_language = self
            .kind
            .as_ref()
            .and_then(|kind| comic_type_language(&kind.name))
            .map(str::to_owned);
        let content_rating = match self.content_rating.as_deref() {
            Some("safe") => Some(ContentRating::Everyone),
            Some("suggestive") => Some(ContentRating::Teen),
            Some("erotica") => Some(ContentRating::Mature),
            Some("pornographic") => Some(ContentRating::Adults),
            _ => None,
        };
        let mut extra_info = Vec::new();
        if let Some(released) = self
            .release_date
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            extra_info.push(ExtraInfo {
                label: "Released".to_owned(),
                value: released.to_owned(),
            });
        }
        if let Some(cr) = self.content_rating.as_deref().map(capitalized) {
            let trimmed = cr.trim();
            if !trimmed.is_empty() {
                extra_info.push(ExtraInfo {
                    label: "Content Rating".to_owned(),
                    value: trimmed.to_owned(),
                });
            }
        }
        let external_links = self
            .trackers
            .iter()
            .flatten()
            .filter_map(|tracker| {
                let url = tracker.url.trim();
                (!url.is_empty()).then(|| ExternalLink {
                    label: tracker_name(&tracker.slug).trim().to_owned(),
                    url: url.to_owned(),
                    language: None,
                })
            })
            .collect();
        let trackers = parse_trackers(
            self.trackers
                .iter()
                .flatten()
                .map(|tracker| tracker.url.as_str()),
        );
        SManga {
            url: manga_url.to_owned(),
            title: Some(self.name.clone()),
            thumbnail_url: self.cover.clone(),
            author: joined(self.authors.as_deref()),
            artist: joined(self.artists.as_deref()),
            genre: self.genre_names(include_tags),
            original_language,
            status: status_code(self.status.as_deref()),
            description: self.description(),
            extra_info,
            content_rating,
            rating,
            alt_titles: self.clean_alt_titles(),
            external_links,
            trackers,
            memo: memo(&self.id),
            ..SManga::default()
        }
    }

    fn clean_alt_titles(&self) -> Vec<String> {
        let title_trimmed = self.name.trim();
        let mut out = Vec::new();
        for name in self.alt_titles() {
            let trimmed = name.trim();
            if !trimmed.is_empty()
                && !trimmed.eq_ignore_ascii_case(title_trimmed)
                && !out.iter().any(|existing: &String| existing == trimmed)
            {
                out.push(trimmed.to_owned());
            }
        }
        out
    }

    pub fn genre_names(&self, include_tags: bool) -> Option<String> {
        let mut names: Vec<String> = Vec::new();
        if let Some(kind) = self.kind.as_ref().filter(|kind| kind.name != "other") {
            names.push(capitalized(&kind.name));
        }
        let groups = [&self.demographics, &self.formats, &self.genres];
        names.extend(
            groups
                .into_iter()
                .flatten()
                .flatten()
                .map(|entity| entity.name.clone()),
        );
        if include_tags {
            names.extend(self.tags.iter().flatten().map(|entity| entity.name.clone()));
        }
        let mut seen: Vec<String> = Vec::new();
        names.retain(|name| {
            let key = name.to_lowercase();
            let fresh = !seen.contains(&key);
            seen.push(key);
            fresh
        });
        (!names.is_empty()).then(|| names.join(", "))
    }

    pub fn alt_titles(&self) -> Vec<String> {
        self.alt_names
            .iter()
            .flatten()
            .map(|entity| entity.name.clone())
            .filter(|name| *name != self.name)
            .collect()
    }

    fn description(&self) -> Option<String> {
        let mut description = Description::default();
        let votes = self.ratings_count.filter(|count| *count > 0);
        description.rating(self.rating.filter(|_| votes.is_some()), 5, votes);
        description.info(&[
            self.release_date.clone(),
            self.content_rating.as_deref().map(capitalized),
        ]);
        description.markdown(self.summary.as_deref());
        description.alt_titles(&self.alt_titles(), "Alternative Names");
        let links: Vec<(String, String)> = self
            .trackers
            .iter()
            .flatten()
            .map(|tracker| (tracker_name(&tracker.slug), tracker.url.clone()))
            .collect();
        description.links(&links, "Links");
        description.build()
    }
}

pub(crate) fn memo(id: &str) -> Map<String, Value> {
    let mut memo = Map::new();
    memo.insert("id".to_owned(), Value::String(id.to_owned()));
    memo
}

pub(crate) fn manga_id(manga: &SManga) -> Option<String> {
    manga
        .memo
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn joined(entities: Option<&[Entity]>) -> Option<String> {
    let names: Vec<&str> = entities
        .unwrap_or_default()
        .iter()
        .map(|entity| entity.name.as_str())
        .collect();
    (!names.is_empty()).then(|| names.join(", "))
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map_or_default(|first| first.to_uppercase().chain(chars).collect())
}

fn status_code(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("cancelled") => 5,
        Some("hiatus") => 6,
        _ => 0,
    }
}

fn tracker_name(slug: &str) -> String {
    match slug {
        "anilist" => "AniList",
        "mal" => "MyAnimeList",
        "mangadex" => "MangaDex",
        "mangaupdates" => "MangaUpdates",
        "mangabaka" => "MangaBaka",
        other => other,
    }
    .to_owned()
}

fn parse_instant(text: &str) -> i64 {
    DateTime::parse_from_rfc3339(text).map_or(0, |time| time.timestamp_millis())
}
