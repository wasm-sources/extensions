#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;
mod nextjs;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    ContentRating, Fetched, Filter, FilterChange, MangaStats, MangaUpdate, MangasPage, Page,
    PrefValue, Preference, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::metadata::{chapter_number_string, rating_from_scale};
use ext_common::{Net, Request};
use regex::Regex;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::MarkdownBuilder;
use crate::nextjs::extract_nextjs_rsc;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://toonjai.com";
const SOURCE_ID: i64 = 4_083_371_529_884_897_098;
const NEXT_PAGE: &str = "หน้าถัดไป";

const CATEGORIES: &[(&str, &str)] = &[
    ("ทั้งหมด", ""),
    ("ต่อสู้", "action"),
    ("ผู้ใหญ่", "adult"),
    ("ผจญภัย", "adventure"),
    ("ตลก", "comedy"),
    ("โดจิน", "doujin"),
    ("ดราม่า", "drama"),
    ("ลามก", "ecchi"),
    ("แฟนตาซี", "fantasy"),
    ("ต่างโลก", "isekai"),
    ("มังงะญี่ปุ่น", "manga"),
    ("มังงะจีน", "manhua"),
    ("มังงะเกาหลี", "manhwa"),
    ("มังงะแนะนำ", "recommends"),
    ("โรแมนติก", "romance"),
    ("ไซไฟ", "sci-fi"),
    ("เกิดใหม่", "tensei"),
    ("มังงะวาย", "yaoi"),
];

#[derive(Deserialize)]
struct ItemsDto {
    items: Vec<ContentDto>,
}

static SCRIPT_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    #[expect(clippy::expect_used, reason = "static regex is valid")]
    Regex::new(r#"/_next/static/chunks/[^"\\]+\.js"#).expect("script regex")
});

static ACTION_ID_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    #[expect(clippy::expect_used, reason = "static regex is valid")]
    Regex::new(r#"createServerReference\)?\("(\w+)"[^)]*"getEpisodeImages"\)"#)
        .expect("action id regex")
});

#[derive(Deserialize)]
struct ContentDto {
    name: String,
    slug: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default, rename = "countryOrigin")]
    country_origin: Option<String>,
    #[serde(default, rename = "ageRating")]
    age_rating: Option<String>,
    #[serde(default, rename = "thumbnailImage")]
    thumbnail_image: Option<String>,
    #[serde(default, rename = "coverImage")]
    cover_image: Option<String>,
    #[serde(default, rename = "viewTotal")]
    view_total: Option<i64>,
    #[serde(default, rename = "likeTotal")]
    like_total: Option<i64>,
    #[serde(default, rename = "bookmarkTotal")]
    bookmark_total: Option<i64>,
    #[serde(default, rename = "ratingValue")]
    rating_value: f64,
    #[serde(default, rename = "ratingTotal")]
    rating_total: i64,
    #[serde(default, rename = "completionStatus")]
    completion_status: Option<String>,
    #[serde(default)]
    genres: Vec<GenreDto>,
    #[serde(default)]
    episodes: Vec<EpisodeDto>,
}

impl ContentDto {
    fn to_smanga(&self) -> SManga {
        let genres: Vec<String> = self.genres.iter().map(|g| g.label().to_owned()).collect();
        let genre = (!genres.is_empty()).then(|| genres.join(", "));
        let status = match self.completion_status.as_deref() {
            Some("ONGOING") => 1,
            Some("COMPLETED") => 2,
            _ => 0,
        };
        let original_language = match self.country_origin.as_deref() {
            Some("jp") => Some("ja".to_owned()),
            Some("kr") => Some("ko".to_owned()),
            Some("cn") => Some("zh".to_owned()),
            other => other.map(str::to_owned),
        };
        let content_rating = match self.age_rating.as_deref() {
            Some("G" | "PG") => Some(ContentRating::Everyone),
            Some("R") => Some(ContentRating::Mature),
            Some("NC") => Some(ContentRating::Adults),
            _ => None,
        };
        #[expect(
            clippy::as_conversions,
            clippy::cast_precision_loss,
            reason = "rating counts are small integers"
        )]
        let total = self.rating_total as f64;
        let rating = (self.rating_total > 0)
            .then_some(self.rating_value / total)
            .and_then(|v| rating_from_scale(v, 5.0, i32::try_from(self.rating_total).ok()));
        let mut description = MarkdownBuilder::new();
        if let Some(html) = &self.description {
            description.description_html(html, false);
        }
        SManga {
            url: format!("/content/{}", self.slug),
            title: Some(self.name.clone()),
            thumbnail_url: self.thumbnail_image.clone(),
            banner: self.cover_image.clone(),
            status,
            original_language,
            content_rating,
            rating,
            description: description.build(),
            genre,
            genres,
            stats: MangaStats {
                views: self.view_total,
                likes: self.like_total,
                followers: self.bookmark_total,
            },
            ..SManga::default()
        }
    }

    fn to_smanga_details(&self) -> SManga {
        let mut manga = self.to_smanga();
        manga.initialized = true;
        manga
    }

    fn to_schapters(&self) -> Vec<SChapter> {
        let mut episodes: Vec<&EpisodeDto> = self.episodes.iter().collect();
        episodes.sort_by(|a, b| b.no.total_cmp(&a.no));
        episodes
            .into_iter()
            .map(|episode| episode.to_schapter(&self.slug))
            .collect()
    }
}

#[derive(Deserialize)]
struct GenreDto {
    name: String,
}

impl GenreDto {
    fn label(&self) -> &str {
        self.name
            .split_once(" - ")
            .map_or(self.name.as_str(), |(_, label)| label)
    }
}

#[derive(Deserialize)]
struct EpisodeDto {
    no: f64,
    #[serde(default)]
    name: Option<String>,
    #[serde(default, rename = "publishedAt")]
    published_at: Option<String>,
}

impl EpisodeDto {
    fn to_schapter(&self, slug: &str) -> SChapter {
        let number = format_number(self.no);
        let label = format!("ตอนที่ {number}");
        let name = [
            Some(label.clone()),
            self.name
                .clone()
                .filter(|name| !name.trim().is_empty() && *name != label),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "SChapter.chapter_number is f32 (ADR-010)"
        )]
        let chapter_number = self.no as f32;
        SChapter {
            url: format!("/content/{slug}/episode/{number}"),
            name,
            chapter_number,
            number: Some(chapter_number_string(self.no)),
            scanlator: None,
            date_upload: self
                .published_at
                .as_deref()
                .and_then(|date| DateTime::parse_from_rfc3339(date).ok())
                .map_or(0, |date| date.timestamp_millis()),
            memo: serde_json::Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct ReaderDto {
    images: Vec<String>,
    #[serde(default, rename = "isRestricted")]
    is_restricted: bool,
    #[serde(default)]
    slug: String,
    #[serde(default, rename = "episodeNo")]
    episode_no: Value,
}

#[derive(Deserialize)]
struct ImagesDto {
    #[serde(rename = "a")]
    images: Vec<String>,
}

pub struct Toonjai {
    info: SourceInfo,
    net: Net,
    images_action_id: Mutex<Option<(String, String)>>,
}

impl Toonjai {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Toonjai".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Toonjai ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            images_action_id: Mutex::new(None),
        }
    }

    async fn get_images_action_id(&self, rsc: &str) -> Result<String, SourceError> {
        if let Ok(guard) = self.images_action_id.lock()
            && let Some((script, id)) = guard.as_ref()
            && rsc.contains(script.as_str())
        {
            return Ok(id.clone());
        }
        let mut scripts: Vec<String> = Vec::new();
        for m in SCRIPT_REGEX.find_iter(rsc) {
            let s = m.as_str().to_owned();
            if !scripts.contains(&s) {
                scripts.push(s);
            }
        }
        let base = parse_url(BASE_URL)?;
        for script in scripts.into_iter().rev() {
            let url = base
                .join(&script)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let code = self
                .net
                .send(Request::get(url.as_str()))
                .await?
                .success()?
                .text();
            if let Some(caps) = ACTION_ID_REGEX.captures(&code)
                && let Some(id) = caps.get(1)
            {
                let id_str = id.as_str().to_owned();
                if let Ok(mut guard) = self.images_action_id.lock() {
                    *guard = Some((script, id_str.clone()));
                }
                return Ok(id_str);
            }
        }
        Err(SourceError::Other("action id not found".to_owned()))
    }

    async fn get_restricted_images(
        &self,
        chapter_url: &str,
        rsc: &str,
        reader: &ReaderDto,
    ) -> Result<Vec<String>, SourceError> {
        let action_id = self.get_images_action_id(rsc).await?;
        let body = serde_json::json!([reader.slug, reader.episode_no]).to_string();
        let response = self
            .net
            .send(
                Request::post(chapter_url, body.into_bytes())
                    .header("Accept", "text/x-component")
                    .header("Content-Type", "text/plain;charset=UTF-8")
                    .header("Next-Action", action_id)
                    .header("Referer", chapter_url),
            )
            .await?
            .success()?;
        let text = response.text();
        let Some(value) = extract_nextjs_rsc(&text, &|v| {
            v.as_object()
                .is_some_and(|obj| obj.get("a").is_some_and(Value::is_array))
        }) else {
            return Err(SourceError::Other("missing restricted images".to_owned()));
        };
        let dto: ImagesDto =
            serde_json::from_value(value).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(dto.images)
    }

    async fn get_rsc(&self, mut url: Url) -> Result<String, SourceError> {
        url.query_pairs_mut().append_pair("_rsc", "");
        let response = self
            .net
            .send(Request::get(url.as_str()).header("RSC", "1"))
            .await?
            .success()?;
        Ok(response.text())
    }

    async fn get_manga_list(
        &self,
        path: &str,
        page: i32,
        query: &str,
    ) -> Result<MangasPage, SourceError> {
        let url = page_url(path, page, query)?;
        let rsc = self.get_rsc(url).await?;
        let mangas = items(&rsc)?.iter().map(ContentDto::to_smanga).collect();
        Ok(MangasPage {
            mangas,
            has_next_page: has_next_page(&rsc)?,
        })
    }

    async fn find_content(&self, slug: &str) -> Result<Option<ContentDto>, SourceError> {
        let rsc = self
            .get_rsc(parse_url(&format!("{BASE_URL}/content/{slug}"))?)
            .await?;
        let found = extract_nextjs_rsc(&rsc, &|value| {
            value.as_object().is_some_and(|object| {
                object.get("slug").and_then(Value::as_str) == Some(slug)
                    && object.contains_key("episodes")
            })
        });
        match found {
            Some(value) => serde_json::from_value(value)
                .map(Some)
                .map_err(|error| SourceError::Other(error.to_string())),
            None => Ok(None),
        }
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[async_trait]
impl Source for Toonjai {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "หมวดหมู่".to_owned(),
            values: CATEGORIES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        }])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_manga_list("popular", page, "").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_manga_list("latest", page, "").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let category = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .and_then(|state| CATEGORIES.get(state))
            .map_or("", |(_, slug)| *slug);
        let path = if category.is_empty() {
            "latest".to_owned()
        } else {
            format!("categories/{category}")
        };
        self.get_manga_list(&path, page, query.trim()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga.url.rsplit('/').next().unwrap_or_default();
        let content = self
            .find_content(slug)
            .await?
            .ok_or_else(|| SourceError::Other("missing content".to_owned()))?;
        Ok(MangaUpdate {
            manga: content.to_smanga_details(),
            chapters: content.to_schapters(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = format!("{BASE_URL}{}", chapter.url);
        let rsc = self.get_rsc(parse_url(&chapter_url)?).await?;
        let Some(reader) = extract_nextjs_rsc(&rsc, &|value| {
            value.as_object().is_some_and(|object| {
                object.contains_key("images") && object.contains_key("isRestricted")
            })
        }) else {
            return Err(SourceError::Other("missing reader".to_owned()));
        };
        let reader: ReaderDto = serde_json::from_value(reader)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let images = if reader.is_restricted {
            self.get_restricted_images(&chapter_url, &rsc, &reader)
                .await?
        } else {
            reader.images
        };
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn parse_url(url: &str) -> Result<Url, SourceError> {
    Url::parse(url).map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))
}

fn page_url(path: &str, page: i32, query: &str) -> Result<Url, SourceError> {
    let mut url = parse_url(BASE_URL)?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("base url cannot have a path".to_owned()))?;
        segments.clear();
        for segment in path.split('/').filter(|segment| !segment.is_empty()) {
            segments.push(segment);
        }
    }
    if !query.is_empty() || page > 1 {
        let mut pairs = url.query_pairs_mut();
        if !query.is_empty() {
            pairs.append_pair("q", query);
        }
        if page > 1 {
            pairs.append_pair("page", &page.to_string());
        }
    }
    Ok(url)
}

fn items(rsc: &str) -> Result<Vec<ContentDto>, SourceError> {
    let found = extract_nextjs_rsc(rsc, &|value| {
        value
            .as_object()
            .is_some_and(|object| object.contains_key("items"))
    });
    match found {
        Some(value) => serde_json::from_value::<ItemsDto>(value)
            .map(|items| items.items)
            .map_err(|error| SourceError::Other(error.to_string())),
        None => Ok(Vec::new()),
    }
}

fn has_next_page(rsc: &str) -> Result<bool, SourceError> {
    let found = extract_nextjs_rsc(rsc, &|value| {
        value.as_object().is_some_and(|object| {
            object.get("aria-label").and_then(Value::as_str) == Some(NEXT_PAGE)
        })
    });
    match found {
        Some(value) => {
            if value.get("href").and_then(Value::as_str).is_some() {
                Ok(true)
            } else {
                Err(SourceError::Other("invalid navigation link".to_owned()))
            }
        }
        None => Ok(false),
    }
}

fn format_number(no: f64) -> String {
    let formatted = no.to_string();
    formatted
        .strip_suffix(".0")
        .unwrap_or(&formatted)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_links_and_names_are_built_from_episodes() {
        let episode = EpisodeDto {
            no: 102.0,
            name: Some("END".to_owned()),
            published_at: Some("2026-06-16T15:37:02.000Z".to_owned()),
        };
        let chapter = episode.to_schapter("jinx");
        assert_eq!(chapter.url, "/content/jinx/episode/102");
        assert_eq!(chapter.name, "ตอนที่ 102 END");
        assert_eq!(chapter.chapter_number, 102.0);
        assert_eq!(chapter.date_upload, 1_781_624_222_000);
    }

    #[test]
    fn blank_episode_names_fall_back_to_the_label() {
        let episode = EpisodeDto {
            no: 1.0,
            name: Some("ตอนที่ 1".to_owned()),
            published_at: None,
        };
        let chapter = episode.to_schapter("x");
        assert_eq!(chapter.name, "ตอนที่ 1");
        assert_eq!(chapter.date_upload, 0);
    }

    #[test]
    fn genre_labels_use_the_thai_part() {
        assert_eq!(
            GenreDto {
                name: "Drama - ดราม่า".to_owned()
            }
            .label(),
            "ดราม่า"
        );
        assert_eq!(
            GenreDto {
                name: "Drama".to_owned()
            }
            .label(),
            "Drama"
        );
    }

    #[test]
    fn list_urls_put_query_before_the_rsc_parameter() {
        let url = page_url("latest", 2, "love").unwrap();
        assert_eq!(url.as_str(), "https://toonjai.com/latest?q=love&page=2");
        let url = page_url("categories/action", 1, "").unwrap();
        assert_eq!(url.as_str(), "https://toonjai.com/categories/action");
    }
}
