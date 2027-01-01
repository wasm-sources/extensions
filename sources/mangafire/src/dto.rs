use std::collections::BTreeMap;

use ext_common::api::{
    ContentRating, ExternalLink, ExtraInfo, MangaTracker, MangasPage, Page, SChapter, SManga,
};
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use serde::Deserialize;
use serde_json::Value;

use crate::markdown;

#[derive(Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
pub(crate) struct Items<T> {
    #[serde(default)]
    pub(crate) items: Vec<T>,
    pub(crate) meta: Option<Meta>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Meta {
    #[serde(default = "first_page")]
    pub(crate) last_page: i32,
    #[serde(default)]
    has_next: bool,
}

const fn first_page() -> i32 {
    1
}

#[derive(Deserialize)]
pub(crate) struct Data<T> {
    pub(crate) data: T,
}

#[derive(Deserialize)]
pub(crate) struct Tags {
    #[serde(default)]
    pub(crate) data: Vec<Tag>,
}

#[derive(Deserialize)]
pub(crate) struct Tag {
    pub(crate) id: i32,
    #[serde(rename = "type")]
    pub(crate) kind: String,
}

#[derive(Deserialize)]
pub(crate) struct Manga {
    hid: String,
    slug: Option<String>,
    title: String,
    poster: Option<Poster>,
}

#[derive(Deserialize)]
struct Poster {
    large: Option<String>,
    medium: Option<String>,
    small: Option<String>,
}

impl Manga {
    fn into_manga(self) -> SManga {
        let mut url = format!("/title/{}", self.hid);
        if let Some(slug) = self.slug {
            url.push('-');
            url.push_str(&slug);
        }
        SManga {
            url,
            title: Some(self.title),
            thumbnail_url: self
                .poster
                .and_then(|poster| poster.large.or(poster.medium).or(poster.small)),
            ..SManga::default()
        }
    }
}

impl Items<Manga> {
    pub(crate) fn into_page(self) -> MangasPage {
        MangasPage {
            mangas: self.items.into_iter().map(Manga::into_manga).collect(),
            has_next_page: self.meta.is_some_and(|meta| meta.has_next),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Details {
    #[serde(flatten)]
    manga: Manga,
    #[serde(rename = "type")]
    kind: Option<String>,
    status: Option<String>,
    content_rating: Option<String>,
    synopsis_html: Option<String>,
    authors: Option<Vec<Entity>>,
    artists: Option<Vec<Entity>>,
    genres: Option<Vec<Entity>>,
    themes: Option<Vec<Entity>>,
    demographics: Option<Vec<Entity>>,
    year: Option<i32>,
    rating: Option<f32>,
    rating_count: Option<i32>,
    alt_titles: Option<Vec<String>>,
    links: Option<Value>,
}

#[derive(Deserialize)]
struct Entity {
    title: String,
}

fn entity_names(entities: Vec<Entity>) -> impl Iterator<Item = String> {
    entities.into_iter().map(|entity| entity.title)
}

fn capitalized(value: &str) -> String {
    let mut chars = value.chars();
    chars
        .next()
        .map_or_else(String::new, |ch| ch.to_uppercase().chain(chars).collect())
}

impl Details {
    pub(crate) fn into_manga(self) -> SManga {
        let description = self.description();
        let trackers = self.tracker_ids();
        let external_links = self.external_links();
        let rating = match (self.rating, self.rating_count) {
            (Some(score), Some(count)) if count > 0 => {
                rating_from_scale(f64::from(score), 10.0, Some(count))
            }
            _ => None,
        };
        let extra_info = self.year.map_or_default(|year| {
            vec![ExtraInfo {
                label: "Year".to_owned(),
                value: year.to_string(),
            }]
        });
        let genres: Vec<String> = self
            .kind
            .as_deref()
            .map(capitalized)
            .into_iter()
            .chain(entity_names(self.genres.unwrap_or_default()))
            .chain(entity_names(self.demographics.unwrap_or_default()))
            .chain(entity_names(self.themes.unwrap_or_default()))
            .collect();
        let original_language = self
            .kind
            .as_deref()
            .and_then(comic_type_language)
            .map(str::to_owned);
        let alt_titles = self.alt_titles.unwrap_or_default();
        let mut manga = self.manga.into_manga();
        manga.artist = self
            .artists
            .map(|items| entity_names(items).collect::<Vec<_>>().join(", "));
        manga.author = self
            .authors
            .map(|items| entity_names(items).collect::<Vec<_>>().join(", "));
        manga.description = description;
        manga.genre = Some(genres.join(", "));
        manga.genres = genres;
        manga.alt_titles = alt_titles;
        manga.original_language = original_language;
        manga.rating = rating;
        manga.extra_info = extra_info;
        manga.external_links = external_links;
        manga.status = match self.status.as_deref().map(str::to_lowercase).as_deref() {
            Some("releasing") => 1,
            Some("finished") => 2,
            Some("on_hiatus") => 6,
            Some("discontinued") => 5,
            Some("not_yet_released") => 8,
            _ => 0,
        };
        manga.content_rating = match self.content_rating.as_deref() {
            Some("safe") => Some(ContentRating::Everyone),
            Some("suggestive") => Some(ContentRating::Teen),
            Some("erotica") => Some(ContentRating::Mature),
            Some("pornographic") => Some(ContentRating::Adults),
            _ => None,
        };
        manga.trackers = trackers;
        manga.initialized = true;
        manga
    }

    fn external_links(&self) -> Vec<ExternalLink> {
        let Some(links) = self.links.as_ref().and_then(Value::as_object) else {
            return Vec::new();
        };
        links
            .iter()
            .filter_map(|(key, url)| {
                let label = match key.as_str() {
                    "mal" => "MyAnimeList",
                    "al" => "AniList",
                    "mu" => "MangaUpdates",
                    "md" => "MangaDex",
                    "mb" => "MangaBaka",
                    _ => return None,
                };
                let url = url.as_str()?.trim();
                (!url.is_empty()).then(|| ExternalLink {
                    label: label.to_owned(),
                    url: url.to_owned(),
                    language: None,
                })
            })
            .collect()
    }

    fn tracker_ids(&self) -> BTreeMap<MangaTracker, String> {
        let mut out = BTreeMap::new();
        let Some(links) = self.links.as_ref().and_then(Value::as_object) else {
            return out;
        };
        let extract = |key: &str| -> Option<String> {
            let raw = match links.get(key)? {
                Value::String(v) if !v.trim().is_empty() => v.clone(),
                Value::Number(n) => n.to_string(),
                Value::Null
                | Value::Bool(_)
                | Value::String(_)
                | Value::Array(_)
                | Value::Object(_) => return None,
            };
            if let Ok(parsed) = url::Url::parse(&raw) {
                parsed
                    .path_segments()
                    .and_then(|mut s| s.rfind(|seg| !seg.is_empty()))
                    .map(str::to_owned)
            } else {
                Some(raw)
            }
        };
        if let Some(id) = extract("al") {
            out.insert(MangaTracker::AniList, id);
        }
        if let Some(id) = extract("mb") {
            out.insert(MangaTracker::MangaBaka, id);
        }
        if let Some(id) = extract("mu").and_then(|s| {
            u64::from_str_radix(&s, 36)
                .ok()
                .map(|n| n.to_string())
                .or(Some(s))
        }) {
            out.insert(MangaTracker::MangaUpdates, id);
        }
        if let Some(id) = extract("mal") {
            out.insert(MangaTracker::MyAnimeList, id);
        }
        out
    }

    fn description(&self) -> Option<String> {
        let mut sections = Vec::new();
        if let (Some(rating), Some(count)) = (self.rating, self.rating_count)
            && rating.is_finite()
            && count > 0
        {
            let mut line = markdown::rating(rating, count);
            if let Some(year) = self.year {
                line.push('\n');
                line.push_str(&year.to_string());
            }
            sections.push(line);
        } else if let Some(year) = self.year {
            sections.push(year.to_string());
        }
        if let Some(html) = &self.synopsis_html {
            let synopsis = markdown::html(html);
            if !synopsis.is_empty() {
                sections.push(synopsis);
            }
        }
        if let Some(titles) = &self.alt_titles {
            sections.extend(markdown::list(
                "Alternative Names",
                markdown::alt_titles(titles),
            ));
        }
        if let Some(links) = self.links.as_ref().and_then(Value::as_object) {
            let links = links.iter().filter_map(|(key, url)| {
                let label = match key.as_str() {
                    "mal" => "MyAnimeList",
                    "al" => "AniList",
                    "mu" => "MangaUpdates",
                    "md" => "MangaDex",
                    "mb" => "MangaBaka",
                    _ => return None,
                };
                let url = match url {
                    Value::String(url) if !url.trim().is_empty() => url.clone(),
                    Value::String(_) | Value::Array(_) | Value::Object(_) => return None,
                    primitive @ (Value::Null | Value::Bool(_) | Value::Number(_)) => {
                        primitive.to_string()
                    }
                };
                Some(markdown::link(label, &url))
            });
            sections.extend(markdown::list("Links", links));
        }
        (!sections.is_empty()).then(|| sections.join("\n\n"))
    }
}

#[derive(Deserialize)]
pub(crate) struct Volume {
    id: i32,
    number: i32,
    name: Option<String>,
    pub(crate) language: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Chapter {
    id: i32,
    number: f32,
    name: Option<String>,
    created_at: Option<i64>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

fn release_name(prefix: &str, number: &str, name: Option<&str>) -> String {
    let mut label = format!("{prefix} {number}");
    if let Some(name) = name.filter(|name| !name.trim().is_empty()) {
        label.push_str(" - ");
        label.push_str(name);
    }
    label
}

impl Volume {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "The original stores volume numbers as Float"
    )]
    pub(crate) fn into_chapter(self, manga_url: &str) -> SChapter {
        SChapter {
            url: format!("{manga_url}/volume/{}", self.id),
            name: release_name("Vol.", &self.number.to_string(), self.name.as_deref()),
            chapter_number: self.number as f32,
            number: Some(self.number.to_string()),
            ..SChapter::default()
        }
    }
}

impl Chapter {
    pub(crate) fn into_chapter(self, manga_url: &str, language: &str) -> SChapter {
        let number = self.number.to_string();
        SChapter {
            url: format!("{manga_url}/{}-chapter-{number}-{language}", self.id),
            name: release_name("Ch.", &number, self.name.as_deref()),
            chapter_number: self.number,
            number: Some(chapter_number_string(f64::from(self.number))),
            scanlators: self.kind.clone().into_iter().collect(),
            scanlator: self.kind,
            date_upload: self.created_at.unwrap_or_default().wrapping_mul(1000),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Pages {
    pages: Vec<Image>,
}

#[derive(Deserialize)]
struct Image {
    url: String,
}

impl Pages {
    pub(crate) fn into_pages(self) -> Vec<Page> {
        self.pages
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
}
