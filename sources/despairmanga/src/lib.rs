#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    ChapterStats, ContentAccess, ExtraInfo, Fetched, Filter, FilterChange, MangaStats, MangaUpdate,
    MangasPage, Page, PrefValue, Preference, SChapter, SManga, Source, SourceError, SourceInfo,
    UpdateStrategy,
};
use ext_common::metadata::{chapter_number_string, rating_from_scale};
use ext_common::{Net, Request, Response};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://despair-world.com";
const SOURCE_ID: i64 = 886_527_590_434_722_171;
const ANON_KEY: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJyb2xlIjoiYW5vbiIsImlzcyI6InN1cGFiYXNlIiwiaWF0IjoxNzkwMzczMDE4LCJleHAiOjE5NDgwNTMwMTh9.xYgAlC_9SuUCdzdff6wBYGWzYFmAI9apP_mk4DCPaVI";
const WORK_COLUMNS: &str =
    "id,slug,title_ar,title_en,cover_url,genres,synopsis,status,author_or_studio";
const CHAPTER_COLUMNS: &str = "id,chapter_number,title,is_free,created_at";
const PAGE_SIZE: usize = 24;
const WORK_ID: &str = "workId";
const CHAPTER_ID: &str = "id";
const UNKNOWN_STATUS: i32 = 0;
const ONGOING_STATUS: i32 = 1;
const COMPLETED_STATUS: i32 = 2;

#[derive(Deserialize)]
struct WorkDto {
    id: String,
    #[serde(default)]
    slug: Option<String>,
    title_ar: Option<String>,
    title_en: Option<String>,
    #[serde(default)]
    cover_url: Option<String>,
    #[serde(default)]
    genres: Option<Vec<String>>,
    #[serde(default)]
    synopsis: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    author_or_studio: Option<String>,
    #[serde(default)]
    release_year: Option<i32>,
    #[serde(default)]
    views_count: Option<i64>,
    #[serde(default)]
    likes_count: Option<i64>,
    #[serde(default)]
    rating_avg: Option<f64>,
    #[serde(default)]
    rating_count: Option<i32>,
}

#[derive(Deserialize)]
struct ChapterDto {
    id: String,
    chapter_number: f64,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    team: Option<String>,
    #[serde(default)]
    is_free: Option<bool>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    views_count: Option<i64>,
}

#[derive(Deserialize)]
struct PagesDto {
    #[serde(default)]
    pages: Option<Vec<String>>,
}

pub struct DespairManga {
    info: SourceInfo,
    net: Net,
}

impl DespairManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Despair Manga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Despair Manga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn api_url(path: &str) -> Result<Url, SourceError> {
        Url::parse(&format!("{BASE_URL}/supabase-api/rest/v1/{path}"))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: Url) -> Result<T, SourceError> {
        let request = Request::get(url.as_str())
            .header("apikey", ANON_KEY)
            .header("Authorization", format!("Bearer {ANON_KEY}"));
        let response: Response = self.net.send(request).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn works(
        &self,
        page: i32,
        order: &str,
        term: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let mut url = Self::api_url("manga_works")?;
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("select", WORK_COLUMNS);
            if let Some(term) = term {
                let escaped = term.trim().replace('\\', "\\\\").replace('"', "\\\"");
                let filter =
                    format!("(title_ar.ilike.\"*{escaped}*\",title_en.ilike.\"*{escaped}*\")");
                query.append_pair("or", &filter);
            }
            query
                .append_pair("order", order)
                .append_pair("limit", &PAGE_SIZE.to_string())
                .append_pair(
                    "offset",
                    &((page - 1) * i32::try_from(PAGE_SIZE).unwrap_or_default()).to_string(),
                );
        }
        let works: Vec<WorkDto> = self.get_json(url).await?;
        let has_next_page = works.len() == PAGE_SIZE;
        Ok(MangasPage {
            mangas: works.iter().map(WorkDto::to_manga).collect::<Vec<_>>(),
            has_next_page,
        })
    }

    async fn work(&self, slug: &str) -> Result<Option<WorkDto>, SourceError> {
        let mut url = Self::api_url("manga_works")?;
        url.query_pairs_mut()
            .append_pair("select", WORK_COLUMNS)
            .append_pair("slug", &format!("eq.{slug}"))
            .append_pair("limit", "1");
        let works: Vec<WorkDto> = self.get_json(url).await?;
        Ok(works.into_iter().next())
    }

    async fn chapters(&self, work_id: &str, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let mut url = Self::api_url("chapters")?;
        url.query_pairs_mut()
            .append_pair("select", CHAPTER_COLUMNS)
            .append_pair("work_id", &format!("eq.{work_id}"))
            .append_pair("order", "chapter_number.desc,id.desc");
        let chapters: Vec<ChapterDto> = self.get_json(url).await?;
        Ok(chapters
            .iter()
            .map(|chapter| chapter.to_chapter(slug))
            .collect())
    }
}

fn slug_of(url: &str) -> Result<String, SourceError> {
    let base = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    let resolved = base
        .join(url)
        .map_err(|error| SourceError::Other(format!("invalid manga url {url}: {error}")))?;
    resolved
        .path_segments()
        .and_then(|mut segments| segments.rfind(|segment| !segment.is_empty()))
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other(format!("manga url has no slug: {url}")))
}

fn kotlin_double(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.1}")
    } else {
        value.to_string()
    }
}

impl WorkDto {
    fn to_manga(&self) -> SManga {
        let main_title = self
            .title_ar
            .as_deref()
            .filter(|title| !title.trim().is_empty())
            .or(self.title_en.as_deref())
            .unwrap_or_default();
        let mut description = String::new();
        if let Some(synopsis) = &self.synopsis {
            description.push_str(synopsis);
        }
        if let Some(title_en) = self.title_en.as_deref()
            && !title_en.trim().is_empty()
            && title_en != main_title
        {
            if !description.is_empty() {
                description.push_str("\n\n");
            }
            description.push_str("أسماء أخرى:\n");
            description.push_str(title_en);
        }
        let status = match self.status.as_deref() {
            Some("مستمر") => ONGOING_STATUS,
            Some("مكتمل") => COMPLETED_STATUS,
            _ => UNKNOWN_STATUS,
        };
        let mut alt_titles = Vec::new();
        if let Some(title_en) = self.title_en.as_deref()
            && !title_en.trim().is_empty()
            && title_en != main_title
        {
            alt_titles.push(title_en.to_owned());
        }
        let rating = self
            .rating_count
            .filter(|count| *count > 0)
            .and_then(|count| {
                self.rating_avg
                    .and_then(|avg| rating_from_scale(avg, 10.0, Some(count)))
            });
        let extra_info = self.release_year.map_or_default(|year| {
            vec![ExtraInfo {
                label: "سنة الإصدار".to_owned(),
                value: year.to_string(),
            }]
        });
        let genres = self.genres.clone().unwrap_or_default();
        SManga {
            url: self.slug.clone().unwrap_or_else(|| self.id.clone()),
            title: Some(main_title.to_owned()),
            alt_titles,
            thumbnail_url: self.cover_url.clone(),
            artist: None,
            author: self
                .author_or_studio
                .clone()
                .filter(|author| !author.trim().is_empty()),
            description: Some(description),
            genre: self.genres.as_ref().map(|list| list.join(", ")),
            genres,
            rating,
            extra_info,
            stats: MangaStats {
                views: self.views_count,
                likes: self.likes_count,
                followers: None,
            },
            status,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: work_memo(&self.id),
            ..Default::default()
        }
    }
}

fn work_memo(id: &str) -> Map<String, Value> {
    let mut memo = Map::new();
    memo.insert(WORK_ID.to_owned(), json!(id));
    memo
}

fn chapter_memo(id: &str) -> Map<String, Value> {
    let mut memo = Map::new();
    memo.insert(CHAPTER_ID.to_owned(), json!(id));
    memo
}

impl ChapterDto {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "SChapter.chapter_number is f32 (ADR-010)"
    )]
    fn to_chapter(&self, slug: &str) -> SChapter {
        let number = kotlin_double(self.chapter_number);
        let number = number.strip_suffix(".0").unwrap_or(&number).to_owned();
        let name = self
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
            .map_or_else(|| format!("الفصل {number}"), str::to_owned);
        SChapter {
            url: format!("/series/{slug}/main/ch/{number}"),
            name: if self.is_free == Some(false) {
                format!("🔒 {name}")
            } else {
                name
            },
            chapter_number: self.chapter_number as f32,
            number: Some(chapter_number_string(self.chapter_number)),
            scanlator: None,
            scanlators: self
                .team
                .as_deref()
                .filter(|team| !team.is_empty())
                .map_or_default(|team| vec![team.to_owned()]),
            content_access: if self.is_free == Some(false) {
                ContentAccess::Locked
            } else {
                ContentAccess::Open
            },
            stats: ChapterStats {
                views: self.views_count,
                likes: None,
            },
            date_upload: self
                .created_at
                .as_deref()
                .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
                .map_or(0, |date| date.timestamp_millis()),
            memo: chapter_memo(&self.id),
            ..Default::default()
        }
    }
}

fn memo_string(manga: &SManga, key: &str) -> Option<String> {
    manga
        .memo
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
}

#[async_trait]
impl Source for DespairManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.works(page, "views_count.desc", None).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.works(page, "updated_at.desc", None).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.works(page, "views_count.desc", Some(query)).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = slug_of(&manga.url)?;
        let cached_id = memo_string(&manga, WORK_ID);
        let work = if fetch_details || cached_id.is_none() {
            Some(
                self.work(&slug)
                    .await?
                    .ok_or_else(|| SourceError::Other("Series not found".to_owned()))?,
            )
        } else {
            None
        };
        let work_id = match (&cached_id, &work) {
            (Some(id), _) => id.clone(),
            (None, Some(work)) => work.id.clone(),
            (None, None) => return Err(SourceError::Other("Series not found".to_owned())),
        };
        let chapters = if fetch_chapters {
            self.chapters(&work_id, &slug).await?
        } else {
            chapters
        };
        let mut manga = work.as_ref().map_or(manga, WorkDto::to_manga);
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = match manga {
            Some(manga) => Some(format!("{BASE_URL}/series/{}", slug_of(&manga.url)?)),
            None => None,
        };
        Ok((
            manga_url,
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_id = chapter
            .memo
            .get(CHAPTER_ID)
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Other("Refresh chapter list".to_owned()))?;
        let mut url = Self::api_url("chapters")?;
        url.query_pairs_mut()
            .append_pair("select", "pages")
            .append_pair("id", &format!("eq.{chapter_id}"));
        let pages: Vec<PagesDto> = self.get_json(url).await?;
        Ok(pages
            .first()
            .and_then(|pages| pages.pages.clone())
            .unwrap_or_default()
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work() -> WorkDto {
        WorkDto {
            id: "wp_1".to_owned(),
            slug: Some("some-slug".to_owned()),
            title_ar: Some("اسم عربي".to_owned()),
            title_en: Some("Some Slug".to_owned()),
            cover_url: None,
            genres: Some(vec!["دراما".to_owned(), "أكشن".to_owned()]),
            synopsis: None,
            status: Some("مكتمل".to_owned()),
            author_or_studio: Some("Someone".to_owned()),
            release_year: None,
            views_count: None,
            likes_count: None,
            rating_avg: None,
            rating_count: None,
        }
    }

    #[test]
    fn builds_the_description_from_synopsis_and_english_title() {
        let manga = work().to_manga();
        assert_eq!(manga.title.as_deref(), Some("اسم عربي"));
        assert_eq!(manga.description.as_deref(), Some("أسماء أخرى:\nSome Slug"));
        assert_eq!(manga.genre.as_deref(), Some("دراما, أكشن"));
        assert_eq!(manga.status, COMPLETED_STATUS);
        assert_eq!(
            manga.memo.get(WORK_ID).and_then(Value::as_str),
            Some("wp_1")
        );
    }

    #[test]
    fn formats_chapter_numbers_and_names() {
        let chapter = ChapterDto {
            id: "c1".to_owned(),
            chapter_number: 208.0,
            title: None,
            team: None,
            is_free: Some(false),
            created_at: Some("2026-12-04T00:17:52.495Z".to_owned()),
            views_count: None,
        };
        let parsed = chapter.to_chapter("slug");
        assert_eq!(parsed.url, "/series/slug/main/ch/208");
        assert_eq!(parsed.name, "🔒 الفصل 208");
        assert_eq!(parsed.chapter_number, 208.0);
        assert_eq!(
            parsed.memo.get(CHAPTER_ID).and_then(Value::as_str),
            Some("c1")
        );
    }

    #[test]
    fn reads_the_slug_from_saved_urls() {
        assert_eq!(slug_of("some-slug").as_deref(), Ok("some-slug"));
        assert_eq!(slug_of("/manga/some-slug/").as_deref(), Ok("some-slug"));
        assert_eq!(slug_of("/zzzz-missing").as_deref(), Ok("zzzz-missing"));
    }
}
