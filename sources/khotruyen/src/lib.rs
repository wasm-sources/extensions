#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDateTime, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://khotruyen.site";
const MANGA_PATH: &str = "truyen";
const GENRE_MEMO: &str = "genre";
const LATEST_SORT: &str = "updated_desc";
const POPULAR_SORT: &str = "views_desc";
const CONTENT_MODE_PREF: &str = "content_mode";
const OVERRIDE_BASE_URL_PREF: &str = "overrideBaseUrl";
const OVERRIDE_BASE_URL_TITLE: &str = "Tên miền tự chọn";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Cập nhật mới", LATEST_SORT),
    ("Cập nhật cũ", "updated_asc"),
    ("Tên A-Z", "title_asc"),
    ("Tên Z-A", "title_desc"),
    ("Chương mới nhất", "chapter_desc"),
    ("Ít chương trước", "chapter_asc"),
    ("Lượt xem cao", POPULAR_SORT),
    ("Đánh giá cao", "rating_desc"),
    ("Nhiều lượt đánh giá", "votes_desc"),
];

const CONTENT_MODES: &[(&str, &str, Option<&str>)] = &[
    ("Manga và Hentai", "both", None),
    ("Chỉ Manga", "manga", Some("safe")),
    ("Chỉ Hentai", "hentai", Some("adult")),
];

pub struct Khotruyen {
    info: SourceInfo,
    net: Net,
    prefs: Mutex<Prefs>,
}

struct Prefs {
    base_url: String,
    content_mode: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            base_url: BASE_URL.to_owned(),
            content_mode: "both".to_owned(),
        }
    }
}

impl Khotruyen {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 2_875_382_840_805_308_911,
                name: "KhoTruyen".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("KhoTruyen ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            prefs: Mutex::new(Prefs::default()),
        }
    }

    fn base_url(&self) -> String {
        self.prefs
            .lock()
            .map_or_else(|_| BASE_URL.to_owned(), |prefs| prefs.base_url.clone())
    }

    fn content_mode(&self) -> String {
        self.prefs
            .lock()
            .map_or_else(|_| "both".to_owned(), |prefs| prefs.content_mode.clone())
    }

    fn api_url(&self) -> Result<String, SourceError> {
        let base = Url::parse(&self.base_url())
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let host = base
            .host_str()
            .ok_or_else(|| SourceError::Other("base url has no host".to_owned()))?;
        Ok(format!("https://api.{host}"))
    }

    fn rating(&self) -> Option<&'static str> {
        let mode = self.content_mode();
        CONTENT_MODES
            .iter()
            .find(|(_, value, _)| *value == mode)
            .and_then(|(_, _, rating)| *rating)
    }

    async fn fetch(&self, url: &str) -> Result<Response, SourceError> {
        let request = Request::get(url).header("Accept", "application/json");
        self.net.send(request).await?.success()
    }

    async fn fetch_json<T: for<'de> Deserialize<'de>>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.fetch(url).await?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    fn story_list_url(
        &self,
        page: i32,
        query: &str,
        sort: &str,
        genres: &[String],
    ) -> Result<Url, SourceError> {
        let mut url = Url::parse(&format!("{}/api/stories", self.api_url()?))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("filter", "manga");
            if let Some(rating) = self.rating() {
                pairs.append_pair("rating", rating);
            }
            pairs.append_pair("sort", sort);
            pairs.append_pair("page", &page.to_string());
            pairs.append_pair("perPage", "20");
            pairs.append_pair("paginated", "1");
            if !query.trim().is_empty() {
                pairs.append_pair("q", query.trim());
            }
            if !genres.is_empty() {
                pairs.append_pair("genres", &genres.join(","));
            }
        }
        Ok(url)
    }

    async fn fetch_list(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let result: StoryListResponse = self.fetch_json(url.as_str()).await?;
        let asset_base = self.api_url()?;
        Ok(MangasPage {
            mangas: result
                .data
                .into_iter()
                .map(|story| story.into_manga(&asset_base))
                .collect(),
            has_next_page: result.meta.page < result.meta.total_pages,
        })
    }

    async fn fetch_story(&self, slug: &str) -> Result<StoryDto, SourceError> {
        self.fetch_json(&format!("{}/api/stories/{slug}", self.api_url()?))
            .await
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.fetch(url).await?.into_fetched())
    }
}

#[async_trait]
impl Source for Khotruyen {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let default = SORT_OPTIONS
            .iter()
            .position(|(_, value)| *value == POPULAR_SORT)
            .unwrap_or(0);
        Ok(vec![
            Filter::Select {
                name: "Sắp xếp theo".to_owned(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: i32::try_from(default).unwrap_or(0),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let (base_url, content_mode) = self.prefs.lock().map_or_else(
            |_| (BASE_URL.to_owned(), "both".to_owned()),
            |prefs| (prefs.base_url.clone(), prefs.content_mode.clone()),
        );
        Ok(vec![
            Preference::EditTextPreference {
                key: Some(OVERRIDE_BASE_URL_PREF.to_owned()),
                title: Some(OVERRIDE_BASE_URL_TITLE.to_owned()),
                summary: Some(base_url.clone()),
                visible: true,
                enabled: true,
                current_value: Some(base_url),
                default: Some(BASE_URL.to_owned()),
                dialog_title: Some(OVERRIDE_BASE_URL_TITLE.to_owned()),
                dialog_message: Some("Bỏ trống để sử dụng giá trị mặc định".to_owned()),
                text: None,
            },
            Preference::ListPreference {
                key: Some(CONTENT_MODE_PREF.to_owned()),
                title: Some("Nội dung hiển thị".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(content_mode),
                default: Some("both".to_owned()),
                entries: CONTENT_MODES
                    .iter()
                    .map(|(label, _, _)| (*label).to_owned())
                    .collect(),
                entry_values: CONTENT_MODES
                    .iter()
                    .map(|(_, value, _)| (*value).to_owned())
                    .collect(),
            },
        ])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let PrefValue::Text(value) = value
            && let Ok(mut prefs) = self.prefs.lock()
        {
            match position {
                0 => {
                    let trimmed = value.trim();
                    prefs.base_url = if trimmed.is_empty() {
                        BASE_URL.to_owned()
                    } else {
                        trimmed.to_owned()
                    };
                }
                1 if CONTENT_MODES.iter().any(|(_, mode, _)| *mode == value) => {
                    prefs.content_mode = value;
                }
                _ => {}
            }
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = self.story_list_url(page, "", POPULAR_SORT, &[])?;
        self.fetch_list(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = self.story_list_url(page, "", LATEST_SORT, &[])?;
        self.fetch_list(&url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .and_then(|index| SORT_OPTIONS.get(index))
            .map_or(POPULAR_SORT, |(_, value)| *value);
        let url = self.story_list_url(page, query, sort, &[])?;
        self.fetch_list(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga_slug(&manga.url);
        let story = self.fetch_story(&slug).await?;
        let asset_base = self.api_url()?;
        let teams = story.translators();
        let chapters = if fetch_chapters {
            story.chapters.as_ref().map_or_else(Vec::new, |chapters| {
                chapters
                    .iter()
                    .filter(|chapter| chapter.media_type.as_deref() == Some("image"))
                    .map(|chapter| SChapter {
                        scanlators: teams.clone(),
                        ..chapter.to_schapter(&story.slug)
                    })
                    .collect()
            })
        } else {
            chapters
        };
        let mut details = story.into_manga(&asset_base);
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.base_url();
        let manga_url = manga.map(|manga| format!("{base}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let base = self.base_url();
        let full = format!("{base}{}", chapter.url);
        let parsed = Url::parse(&full)
            .map_err(|error| SourceError::Other(format!("invalid chapter url: {error}")))?;
        let segments: Vec<&str> = parsed.path_segments().into_iter().flatten().collect();
        let story_slug = segments.get(1).copied().unwrap_or("");
        let chapter_slug = segments.get(3).copied().unwrap_or("");
        let url = format!(
            "{}/api/stories/{story_slug}/chapters/{chapter_slug}",
            self.api_url()?
        );
        let request = Request::get(&url)
            .header("Accept", "application/json")
            .header("Referer", full);
        let response = self.net.send(request).await?.success()?;
        let story: StoryDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let asset_base = self.api_url()?;
        Ok(story
            .chapters
            .into_iter()
            .flatten()
            .find(|candidate| candidate.slug == chapter_slug)
            .map_or_else(Vec::new, |found| found.to_pages(&asset_base)))
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Err(SourceError::Other("missing image url".to_owned())),
        }
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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

#[derive(Deserialize)]
struct StoryListResponse {
    data: Vec<StoryDto>,
    meta: PageMetaDto,
}

#[derive(Deserialize)]
struct PageMetaDto {
    page: i32,
    #[serde(rename = "totalPages")]
    total_pages: i32,
}

#[derive(Deserialize)]
struct StoryDto {
    views: Option<i64>,
    rating: Option<f64>,
    votes: Option<i32>,
    #[serde(rename = "isAdult")]
    is_adult: bool,
    #[serde(rename = "type")]
    _kind: String,
    slug: String,
    title: String,
    cover: Option<String>,
    author: Option<String>,
    status: Option<String>,
    taxonomies: Option<Vec<TaxonomyDto>>,
    contributors: Option<Vec<ContributorDto>>,
    chapters: Option<Vec<ChapterDto>>,
    description: Option<String>,
}

impl StoryDto {
    fn translators(&self) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        self.contributors
            .iter()
            .flatten()
            .filter(|c| matches!(c.role.as_str(), "group" | "translator"))
            .map(|c| c.name.trim())
            .filter(|s| !s.is_empty() && seen.insert(*s))
            .map(str::to_owned)
            .collect()
    }
    fn into_manga(self, asset_base: &str) -> SManga {
        let translators = self.translators();
        let contributors = self.contributors.unwrap_or_default();
        let authors: Vec<&str> = contributors
            .iter()
            .filter(|contributor| contributor.role == "author")
            .map(|contributor| contributor.name.as_str())
            .collect();
        let artists: Vec<&str> = contributors
            .iter()
            .filter(|contributor| contributor.role == "artist")
            .map(|contributor| contributor.name.as_str())
            .collect();
        let genres: Vec<&TaxonomyDto> =
            self.taxonomies
                .as_ref()
                .map_or_else(Vec::new, |taxonomies| {
                    taxonomies
                        .iter()
                        .filter(|taxonomy| taxonomy.group == "genre")
                        .collect()
                });
        let author = if authors.is_empty() {
            self.author.filter(|author| !author.trim().is_empty())
        } else {
            Some(authors.join(", "))
        };
        let artist = (!artists.is_empty()).then(|| artists.join(", "));
        let genre = if genres.is_empty() {
            None
        } else {
            Some(
                genres
                    .iter()
                    .map(|genre| genre.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            )
        };
        let mut memo = Map::new();
        if let Some(first) = genres.first() {
            memo.insert(GENRE_MEMO.to_owned(), Value::String(first.slug.clone()));
        }
        let description = self
            .description
            .map(|description| markdown::paragraphs(&description))
            .map(|description| markdown::escape_markdown(description.trim()))
            .filter(|description| !description.is_empty());
        SManga {
            url: format!("/{MANGA_PATH}/{}", self.slug),
            title: Some(self.title),
            artist,
            author,
            description,
            genres: genres.iter().map(|g| g.name.clone()).collect(),
            original_language: self
                .taxonomies
                .iter()
                .flatten()
                .find(|t| t.group == "content-type")
                .and_then(|t| ext_common::metadata::comic_type_language(&t.name))
                .map(str::to_owned),
            content_rating: self
                .is_adult
                .then_some(ext_common::api::ContentRating::Adults),
            rating: self
                .rating
                .filter(|v| *v > 0.0 && self.votes.unwrap_or(0) > 0)
                .and_then(|v| ext_common::metadata::rating_from_scale(v, 5.0, self.votes)),
            stats: ext_common::api::MangaStats {
                views: self.views,
                ..Default::default()
            },
            extra_info: [("Nhóm dịch", Some(translators.join(", ")))]
                .into_iter()
                .filter_map(|(label, value)| {
                    value
                        .filter(|s| !s.trim().is_empty())
                        .map(|value| ext_common::api::ExtraInfo {
                            label: label.into(),
                            value,
                        })
                })
                .collect(),
            genre,
            status: status_code(self.status.as_deref()),
            thumbnail_url: self.cover.map(|cover| format!("{asset_base}{cover}")),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo,
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct TaxonomyDto {
    group: String,
    slug: String,
    name: String,
}

#[derive(Deserialize)]
struct ContributorDto {
    role: String,
    name: String,
}

#[derive(Deserialize)]
struct ChapterDto {
    slug: String,
    title: String,
    #[serde(rename = "mediaType")]
    media_type: Option<String>,
    num: Option<f64>,
    #[serde(rename = "updatedAt")]
    updated_at: Option<String>,
    pages: Option<Vec<PageDto>>,
}

impl ChapterDto {
    fn to_schapter(&self, story_slug: &str) -> SChapter {
        SChapter {
            url: format!("/{MANGA_PATH}/{story_slug}/chuong/{}", self.slug),
            name: self.title.clone(),
            number: Some(ext_common::metadata::chapter_number_string(
                self.num.unwrap_or(f64::NAN),
            )),
            chapter_number: self.num.map_or(-1.0, |number| {
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_possible_truncation,
                    reason = "SChapter.chapter_number is f32 (ADR-010)"
                )]
                {
                    number as f32
                }
            }),
            scanlator: None,
            date_upload: self
                .updated_at
                .as_deref()
                .map_or(0, |date| parse_chapter_date(date).unwrap_or(0)),
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn to_pages(&self, asset_base: &str) -> Vec<Page> {
        let mut pages: Vec<&PageDto> = self
            .pages
            .as_ref()
            .map_or_else(Vec::new, |pages| pages.iter().collect());
        pages.sort_by_key(|page| page.index);
        pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{asset_base}{}", page.url)),
                music_key: None,
            })
            .collect()
    }
}

#[derive(Deserialize)]
struct PageDto {
    index: i32,
    url: String,
}

fn status_code(status: Option<&str>) -> i32 {
    match status {
        Some("Đang phát hành") => 1,
        Some("Hoàn thành") => 2,
        _ => 0,
    }
}

fn manga_slug(url: &str) -> String {
    url.trim().split('/').nth(2).unwrap_or_default().to_owned()
}

fn parse_chapter_date(raw: &str) -> Option<i64> {
    let naive = NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S").ok()?;
    let zone = FixedOffset::east_opt(7 * 3600)?;
    zone.from_local_datetime(&naive)
        .single()
        .map(|date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_dates_are_read_in_vietnam_time() {
        assert_eq!(
            parse_chapter_date("2026-07-04 11:13:47"),
            Some(1_783_138_427_000)
        );
        assert_eq!(parse_chapter_date("4/7/2026"), None);
    }

    #[test]
    fn story_slug_comes_from_the_manga_path() {
        assert_eq!(manga_slug("/truyen/one-piece-1-128"), "one-piece-1-128");
        assert_eq!(manga_slug(""), "");
    }

    #[test]
    fn status_names_map_to_smanga_codes() {
        assert_eq!(status_code(Some("Đang phát hành")), 1);
        assert_eq!(status_code(Some("Hoàn thành")), 2);
        assert_eq!(status_code(Some("Khác")), 0);
    }
}
