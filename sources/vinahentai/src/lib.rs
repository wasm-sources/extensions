#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Duration, Months, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://vinahentai.love";
const SOURCE_ID: i64 = 4_572_372_176_917_567_711;
const MANGA_PER_PAGE: usize = 24;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const PREF_OVERRIDE_BASE_URL: &str = "overrideBaseUrl";
const CUSTOM_URL_TITLE: &str = "Tên miền tự chọn";
const CUSTOM_URL_DIALOG_MESSAGE: &str = "Bỏ trống để sử dụng giá trị mặc định";

const SORT_VALUES: &[&str] = &["Mới cập nhật", "Xem nhiều", "Đánh giá cao", "Cũ nhất"];
const STATUS_VALUES: &[&str] = &["Tất cả", "Đang tiến hành", "Đã hoàn thành"];

static NUMBER_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[0-9]+").ok());
static PAGE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"page=([0-9]+)").ok());
static IMAGE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"https://[^"'\s\\]+/manga-images/[^"'\s\\]+"#).ok());

#[derive(Clone)]
struct GenreOption {
    name: String,
    slug: String,
}

pub struct VinaHentai {
    info: SourceInfo,
    net: Net,
    now: Clock,
    genres: Mutex<Option<Vec<GenreOption>>>,
    base_url_override: Mutex<Option<String>>,
}

impl VinaHentai {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "VinaHentai".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("VinaHentai ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            genres: Mutex::new(None),
            base_url_override: Mutex::new(None),
        }
    }

    fn current_base_url(&self) -> String {
        self.base_url_override
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
            .unwrap_or_else(|| BASE_URL.to_owned())
    }

    fn cached_genres(&self) -> Option<Vec<GenreOption>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_genres(&self) -> Result<Vec<GenreOption>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!(
                "{}/danh-sach",
                self.current_base_url()
            )))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let link_sel = selector("a[href*='/genres/']")?;
        let mut genres: Vec<GenreOption> = Vec::new();
        for element in doc.select(&link_sel) {
            let href = element.attr("href").unwrap_or_default();
            let slug = href
                .split_once("/genres/")
                .map_or("", |(_, rest)| rest)
                .split(['?', '/'])
                .next()
                .unwrap_or_default();
            let name = jsoup_text(element);
            if slug.is_empty() || name.is_empty() {
                continue;
            }
            if genres.iter().any(|genre| genre.slug == slug) {
                continue;
            }
            genres.push(GenreOption {
                name,
                slug: slug.to_owned(),
            });
        }
        genres.sort_by_key(|genre| genre.name.to_lowercase());
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Ok(genres)
    }

    async fn genres_for_search(&self) -> Vec<GenreOption> {
        if let Some(genres) = self.cached_genres() {
            return genres;
        }
        self.load_genres().await.unwrap_or_default()
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((Html::parse_document(&response.text()), base))
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.current_base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.current_base_url(), chapter.url)
    }

    fn search_url(
        &self,
        path: &str,
        page: i32,
        sort: &str,
        status: &str,
    ) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{}{path}", self.current_base_url()))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("page", &page.to_string())
            .append_pair("sort", sort);
        if !status.is_empty() {
            url.query_pairs_mut().append_pair("status", status);
        }
        Ok(url.into())
    }

    async fn search_blank(
        &self,
        page: i32,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let genres = self.genres_for_search().await;
        let mut genre_slug: Option<String> = None;
        let mut sort = "updatedAt";
        let mut status = "";
        let offset = usize::from(!genres.is_empty());
        for change in filters {
            let Ok(position) = usize::try_from(change.position) else {
                continue;
            };
            let Some(state) = change.select_state else {
                continue;
            };
            if position == 0 && offset == 1 {
                genre_slug = genre_from_state(&genres, state);
            } else if position == offset {
                sort = sort_uri_part(state);
            } else if position == offset + 1 {
                status = status_uri_part(state);
            }
        }
        let url = match genre_slug {
            Some(slug) => self.search_url(&format!("/genres/{slug}"), page, sort, status)?,
            None => self.search_url("/danh-sach", page, sort, status)?,
        };
        let (doc, base) = self.get_doc(&url).await?;
        manga_list(&doc, &base)
    }

    async fn search_by_query(&self, page: i32, query: &str) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{}/search", self.current_base_url()))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("page", &page.to_string())
            .append_pair("q", query);
        let (doc, base) = self.get_doc(url.as_str()).await?;
        manga_search(&doc, &base)
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(&self.current_base_url())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        let detail_url = if segments.first().copied() == Some("truyen-hentai") {
            url.clone()
        } else {
            let (doc, base) = self.get_doc(url.as_str()).await?;
            let start_sel = selector("a[aria-label='Đọc từ đầu']")?;
            if doc.select(&start_sel).next().is_none() {
                return Ok(None);
            }
            let link_sel = selector("a[href*='/truyen-hentai/']")?;
            let Some(href) = doc
                .select(&link_sel)
                .next()
                .map(|el| abs_url(&base, el, "href"))
            else {
                return Ok(None);
            };
            Url::parse(&href)
                .map_err(|error| SourceError::Other(format!("invalid url {href}: {error}")))?
        };
        let detail_segments: Vec<&str> =
            detail_url.path_segments().map_or_default(Iterator::collect);
        let Some(slug) = detail_segments.get(1).filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/truyen-hentai/{slug}/"),
            ..SManga::default()
        };
        Ok(Some(self.fetch_update(&manga).await?))
    }

    async fn fetch_update(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let (doc, base) = self.get_doc(&self.manga_url(manga)).await?;
        let mut details = parse_details(&doc, &base)?;
        details.url.clone_from(&manga.url);
        details.initialized = true;
        Ok(details)
    }

    async fn fetch_chapters(&self, url: &str) -> Result<Vec<SChapter>, SourceError> {
        let (doc, _) = self.get_doc(url).await?;
        let now = (self.now)();
        let link_sel = selector("a.block[href^='/truyen-hentai/']")?;
        let span_sel = selector("span")?;
        let time_sel = selector("time")?;
        let mut chapters: Vec<SChapter> = Vec::new();
        for element in doc.select(&link_sel) {
            let href = element.attr("href").unwrap_or_default();
            if href.matches('/').count() <= 2 {
                continue;
            }
            let name = element
                .select(&span_sel)
                .next()
                .map_or_else(|| jsoup_text(element), jsoup_text);
            let date = element
                .select(&time_sel)
                .next()
                .map(|time| jsoup_text(time));
            let chapter = SChapter {
                url: strip_domain(href),
                name,
                stats: ext_common::api::ChapterStats {
                    views: element
                        .select(&selector("span.text-txt-secondary")?)
                        .next()
                        .and_then(|e| parse_count(&jsoup_text(e))),
                    likes: None,
                },
                date_upload: element
                    .select(&time_sel)
                    .next()
                    .and_then(|e| e.attr("datetime"))
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                    .map_or_else(
                        || parse_relative_date(date.as_deref(), now),
                        |d| d.timestamp_millis(),
                    ),
                ..SChapter::default()
            };
            if chapters.iter().any(|existing| existing.url == chapter.url) {
                continue;
            }
            chapters.push(chapter);
        }
        Ok(chapters)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.current_base_url();
        vec![Preference::EditTextPreference {
            key: Some(PREF_OVERRIDE_BASE_URL.to_owned()),
            title: Some(CUSTOM_URL_TITLE.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(BASE_URL.to_owned()),
            dialog_title: Some(CUSTOM_URL_TITLE.to_owned()),
            dialog_message: Some(CUSTOM_URL_DIALOG_MESSAGE.to_owned()),
            text: None,
        }]
    }
}

fn genre_filter(genres: &[GenreOption]) -> Filter {
    let mut values = vec!["Tất cả".to_owned()];
    values.extend(genres.iter().map(|genre| genre.name.clone()));
    Filter::Select {
        name: "Thể loại".to_owned(),
        values,
        default: 0,
    }
}

fn sort_filter() -> Filter {
    Filter::Select {
        name: "Sắp xếp theo".to_owned(),
        values: SORT_VALUES
            .iter()
            .map(|value| (*value).to_owned())
            .collect(),
        default: 0,
    }
}

fn status_filter() -> Filter {
    Filter::Select {
        name: "Tình trạng".to_owned(),
        values: STATUS_VALUES
            .iter()
            .map(|value| (*value).to_owned())
            .collect(),
        default: 0,
    }
}

fn genre_from_state(genres: &[GenreOption], state: i32) -> Option<String> {
    let index = usize::try_from(state).ok()?;
    if index == 0 {
        return None;
    }
    genres.get(index - 1).map(|genre| genre.slug.clone())
}

fn sort_uri_part(state: i32) -> &'static str {
    match state {
        1 => "views",
        2 => "likes",
        3 => "oldest",
        _ => "updatedAt",
    }
}

fn status_uri_part(state: i32) -> &'static str {
    match state {
        1 => "ongoing",
        2 => "completed",
        _ => "",
    }
}

fn manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let link_sel = selector(".grid a[href*='/truyen-hentai/']")?;
    let title_sel = selector("div[title]")?;
    let img_sel = selector("img")?;
    let mut mangas: Vec<SManga> = Vec::new();
    for element in doc.select(&link_sel) {
        let title = element
            .select(&title_sel)
            .find_map(|div| {
                let title = div.attr("title").unwrap_or_default();
                (!title.trim().is_empty()).then(|| title.to_owned())
            })
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let manga = SManga {
            url: strip_domain(&abs_url(base, element, "href")),
            title: Some(title),
            thumbnail_url: element
                .select(&img_sel)
                .next()
                .map(|img| abs_url(base, img, "src")),
            ..SManga::default()
        };
        if mangas.iter().any(|existing| existing.url == manga.url) {
            continue;
        }
        mangas.push(manga);
    }
    let has_next_page = mangas.len() >= MANGA_PER_PAGE;
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn manga_search(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let link_sel = selector("a.group[href^='/truyen-hentai/']")?;
    let title_sel = selector("h2")?;
    let img_sel = selector("img")?;
    let mut mangas: Vec<SManga> = Vec::new();
    for element in doc.select(&link_sel) {
        let title = element
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let manga = SManga {
            url: strip_domain(&abs_url(base, element, "href")),
            title: Some(title),
            thumbnail_url: element
                .select(&img_sel)
                .next()
                .map(|img| abs_url(base, img, "src")),
            ..SManga::default()
        };
        if mangas.iter().any(|existing| existing.url == manga.url) {
            continue;
        }
        mangas.push(manga);
    }
    let current_page = PAGE_RE
        .as_ref()
        .and_then(|regex| regex.captures(base.as_str()))
        .and_then(|captures| captures.get(1))
        .and_then(|matched| matched.as_str().parse::<i32>().ok())
        .unwrap_or(1);
    let max_sel = selector("input[type=number][max]")?;
    let max_page = doc
        .select(&max_sel)
        .next()
        .and_then(|input| input.attr("max"))
        .and_then(|max| max.trim().parse::<i32>().ok())
        .unwrap_or(1);
    let next_page = current_page.saturating_add(1);
    let anchor_sel = selector(&format!("a[href*='page={next_page}']"))?;
    let button_sel = selector(&format!("button[title*='{next_page}']"))?;
    let has_next_button =
        doc.select(&anchor_sel).next().is_some() || doc.select(&button_sel).next().is_some();
    Ok(MangasPage {
        mangas,
        has_next_page: current_page < max_page || has_next_button,
    })
}

fn publication_status(value: &str) -> i32 {
    let s = value.to_lowercase();
    if s.contains("hoàn thành") {
        2
    } else if s.contains("tiến hành") {
        1
    } else if s.contains("tạm ngưng") || s.contains("tạm dừng") {
        6
    } else if s.contains("hủy") || s.contains("huỷ") {
        5
    } else {
        0
    }
}
fn cover_image(doc: &Html, base: &Url) -> Result<Option<String>, SourceError> {
    let cover = doc
        .select(&selector("img[alt*='Bìa']")?)
        .next()
        .map(|img| abs_url(base, img, "src"))
        .filter(|url| !url.is_empty())
        .or_else(|| {
            selector("img[src*='story-images']")
                .ok()
                .and_then(|sel| doc.select(&sel).next().map(|img| abs_url(base, img, "src")))
        });
    Ok(cover)
}

fn parse_description(doc: &Html) -> Option<String> {
    let sel = selector("#manga-description-section .text-txt-secondary").ok()?;
    let el = doc.select(&sel).next()?;
    let raw: String = el.text().collect();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut builder = ext_common::markdown::MarkdownDescription::default();
    builder.description_text(trimmed);
    builder.build()
}

fn parse_authors(el: Option<scraper::ElementRef<'_>>) -> Result<Option<String>, SourceError> {
    let author_sel = selector("a[href^='/authors/']")?;
    let trunc_sel = selector("span.truncate")?;
    let author_list: Vec<String> = el.map_or_else(Vec::new, |el| {
        el.select(&author_sel)
            .map(|a| {
                a.select(&trunc_sel)
                    .next()
                    .map(jsoup_text)
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| jsoup_text(a))
            })
            .filter(|t| !t.is_empty() && !t.starts_with('+'))
            .collect()
    });
    Ok((!author_list.is_empty()).then(|| author_list.join(", ")))
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = doc
        .select(&selector("h1")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let cover = cover_image(doc, base)?;
    let description = parse_description(doc);
    let body_text = doc
        .select(&selector("body")?)
        .next()
        .map_or_default(jsoup_text);
    let labels = selector("div.w-28")?;
    let label = |s: &str| {
        doc.select(&labels)
            .find(|e| jsoup_text(*e) == s)
            .and_then(|e| e.next_siblings().find_map(scraper::ElementRef::wrap))
    };
    let author = parse_authors(label("Tác giả:"))?;
    let genre_sel = selector("a[href^='/genres/']")?;
    let genres: Vec<String> = label("Thể loại:").map_or_else(Vec::new, |el| {
        el.select(&genre_sel)
            .map(jsoup_text)
            .filter(|t| !t.is_empty() && !t.starts_with('+'))
            .collect()
    });
    let genre: Option<String> = None;
    let status = publication_status(&label("Tình trạng:").map_or(body_text, jsoup_text));
    let count = |css: &str| -> Result<Option<i64>, SourceError> {
        Ok(doc
            .select(&selector(css)?)
            .next()
            .and_then(|e| parse_count(&jsoup_text(e))))
    };
    let time = selector("time")?;
    let alt_titles = doc
        .select(&selector("h1 + div")?)
        .next()
        .map(jsoup_text)
        .filter(|t| !t.is_empty() && t != &title)
        .into_iter()
        .collect();
    Ok(SManga {
        title: Some(title),
        author,
        genre,
        alt_titles,
        original_language: genres
            .iter()
            .find_map(|s| ext_common::metadata::comic_type_language(s))
            .map(str::to_owned),
        genres,
        content_rating: Some(ext_common::api::ContentRating::Adults),
        stats: ext_common::api::MangaStats {
            views: count("span[title='Lượt xem']")?,
            likes: count("span[title='Tổng lượt thích']")?,
            followers: doc
                .select(&selector("span")?)
                .map(jsoup_text)
                .find(|t| t.starts_with("Theo dõi ("))
                .and_then(|s| parse_count(&s)),
        },
        extra_info: [
            (
                "Cập nhật",
                label("Cập nhật:")
                    .and_then(|e| e.select(&time).next())
                    .and_then(|e| e.attr("title"))
                    .map(str::to_owned),
            ),
            (
                "Tổng số trang",
                count("span[title='Tổng số trang']")?.map(|n| n.to_string()),
            ),
            (
                "Mã truyện",
                doc.select(&selector("button[aria-label^='Copy mã truyện']")?)
                    .next()
                    .map(|e| jsoup_text(e).trim_start_matches('#').to_owned()),
            ),
        ]
        .into_iter()
        .filter_map(|(label, value)| {
            Some(ext_common::api::ExtraInfo {
                label: label.to_owned(),
                value: value.filter(|v| !v.is_empty())?,
            })
        })
        .collect(),
        thumbnail_url: cover,
        description,
        status,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_relative_date(raw: Option<&str>, now_ms: i64) -> i64 {
    let Some(text) = raw.filter(|text| !text.trim().is_empty()) else {
        return 0;
    };
    let Some(now) = DateTime::<Utc>::from_timestamp_millis(now_ms) else {
        return 0;
    };
    let Some(number) = NUMBER_RE
        .as_ref()
        .and_then(|regex| regex.find(text))
        .and_then(|matched| matched.as_str().parse::<i64>().ok())
    else {
        return 0;
    };
    let dated = if text.contains("giây") {
        now.checked_sub_signed(Duration::seconds(number))
    } else if text.contains("phút") {
        now.checked_sub_signed(Duration::minutes(number))
    } else if text.contains("giờ") {
        now.checked_sub_signed(Duration::hours(number))
    } else if text.contains("ngày") {
        now.checked_sub_signed(Duration::days(number))
    } else if text.contains("tuần") {
        now.checked_sub_signed(Duration::weeks(number))
    } else if text.contains("tháng") {
        u32::try_from(number)
            .ok()
            .and_then(|months| now.checked_sub_months(Months::new(months)))
    } else if text.contains("năm") {
        u32::try_from(number)
            .ok()
            .and_then(|years| now.checked_sub_months(Months::new(years.saturating_mul(12))))
    } else {
        return 0;
    };
    dated.map_or(0, |date| date.timestamp_millis())
}

#[async_trait]
impl Source for VinaHentai {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            let mut out = Vec::new();
            if !genres.is_empty() {
                out.push(genre_filter(&genres));
            }
            out.push(sort_filter());
            out.push(status_filter());
            return Ok(out);
        }
        let _preload = self.load_genres().await;
        Ok(vec![
            sort_filter(),
            status_filter(),
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(text) = value
            && let Ok(mut guard) = self.base_url_override.lock()
        {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                *guard = None;
            } else if let Ok(parsed) = Url::parse(trimmed) {
                *guard = Some(parsed.origin().ascii_serialization());
            }
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = self.search_url("/danh-sach/", page, "views", "")?;
        let (doc, base) = self.get_doc(&url).await?;
        manga_list(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = self.search_url("/danh-sach/", page, "updatedAt", "")?;
        let (doc, base) = self.get_doc(&url).await?;
        manga_list(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = web_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        if query.trim().is_empty() {
            return self.search_blank(page, filters).await;
        }
        self.search_by_query(page, query).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = self.manga_url(&manga);
        let mut details = {
            let (doc, base) = self.get_doc(&url).await?;
            parse_details(&doc, &base)?
        };
        details.url.clone_from(&manga.url);
        details.initialized = true;
        let chapters = self.fetch_chapters(&url).await?;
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
        let manga_url = manga.map(|manga| self.manga_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(self.chapter_url(chapter)))
            .await?
            .success()?;
        let body = response.text();
        let mut pages: Vec<Page> = Vec::new();
        if let Some(regex) = IMAGE_RE.as_ref() {
            for matched in regex.find_iter(&body) {
                let image_url = matched.as_str().to_owned();
                if pages
                    .iter()
                    .any(|page| page.image_url.as_deref() == Some(image_url.as_str()))
                {
                    continue;
                }
                pages.push(Page {
                    index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                });
            }
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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

fn web_url(query: &str) -> Option<Url> {
    Url::parse(query.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    let Some(value) = element
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return String::new();
    };
    if value.starts_with("//") {
        return format!("{}:{value}", base.scheme());
    }
    if let Some((scheme, rest)) = value.split_once("://")
        && matches!(scheme, "http" | "https")
        && !rest.is_empty()
    {
        return value.to_owned();
    }
    if value.starts_with('/') {
        return format!("{}{value}", base.origin().ascii_serialization());
    }
    base.join(value).map_or_default(Into::into)
}

fn strip_domain(raw_url: &str) -> String {
    if let Some((scheme, rest)) = raw_url.split_once("://")
        && matches!(scheme, "http" | "https")
    {
        return rest
            .find('/')
            .map_or_else(String::new, |index| rest[index..].to_owned());
    }
    raw_url.to_owned()
}

fn parse_count(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let raw = text.get(start..)?;
    let end = raw
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, ',' | '.'))
        .unwrap_or(raw.len());
    let digits = raw.get(..end)?;
    let scale = match raw
        .get(end..)?
        .trim_start()
        .chars()
        .next()
        .unwrap_or(' ')
        .to_ascii_lowercase()
    {
        'k' => 3,
        'm' => 6,
        'b' => 9,
        _ => 0,
    };
    if scale == 0 {
        return digits.replace([',', '.'], "").parse().ok();
    }
    let (whole, fraction) = digits.split_once([',', '.']).unwrap_or((digits, ""));
    let padded = format!("{fraction:0<scale$}");
    format!("{whole}{}", padded.get(..scale)?).parse().ok()
}
#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_644_800_000;

    fn genres() -> Vec<GenreOption> {
        vec![
            GenreOption {
                name: "3D Hentai".to_owned(),
                slug: "3d-hentai".to_owned(),
            },
            GenreOption {
                name: "Action".to_owned(),
                slug: "action".to_owned(),
            },
            GenreOption {
                name: "Adult".to_owned(),
                slug: "adult".to_owned(),
            },
        ]
    }

    #[test]
    fn parses_relative_dates() {
        assert_eq!(
            parse_relative_date(Some("2 ngày trước"), NOW),
            1_796_472_000_000
        );
        assert_eq!(
            parse_relative_date(Some("30 phút trước"), NOW),
            1_796_643_000_000
        );
        assert_eq!(
            parse_relative_date(Some("2 tuần trước"), NOW),
            1_795_435_200_000
        );
        assert_eq!(
            parse_relative_date(Some("10 tháng trước"), NOW),
            1_770_465_600_000
        );
        assert_eq!(
            parse_relative_date(Some("1 năm trước"), NOW),
            1_765_108_800_000
        );
        assert_eq!(parse_relative_date(Some("vừa xong"), NOW), 0);
        assert_eq!(parse_relative_date(None, NOW), 0);
    }

    #[test]
    fn maps_sort_and_status_states() {
        assert_eq!(sort_uri_part(0), "updatedAt");
        assert_eq!(sort_uri_part(1), "views");
        assert_eq!(sort_uri_part(2), "likes");
        assert_eq!(sort_uri_part(3), "oldest");
        assert_eq!(status_uri_part(0), "");
        assert_eq!(status_uri_part(1), "ongoing");
        assert_eq!(status_uri_part(2), "completed");
    }

    #[test]
    fn picks_the_genre_slug_of_a_select_state() {
        let genres = genres();
        assert_eq!(genre_from_state(&genres, 0), None);
        assert_eq!(genre_from_state(&genres, 1).as_deref(), Some("3d-hentai"));
        assert_eq!(genre_from_state(&genres, 3).as_deref(), Some("adult"));
        assert_eq!(genre_from_state(&genres, 4), None);
    }

    #[test]
    fn builds_the_browse_urls() {
        let source = VinaHentai::new("vi", Net::Tape("unused".into()), Arc::new(|| NOW));
        assert_eq!(
            source
                .search_url("/danh-sach/", 1, "views", "")
                .ok()
                .as_deref(),
            Some("https://vinahentai.love/danh-sach/?page=1&sort=views")
        );
        assert_eq!(
            source
                .search_url("/genres/action", 2, "updatedAt", "ongoing")
                .ok()
                .as_deref(),
            Some("https://vinahentai.love/genres/action?page=2&sort=updatedAt&status=ongoing")
        );
        assert_eq!(
            source
                .search_url("/danh-sach", 1, "updatedAt", "")
                .ok()
                .as_deref(),
            Some("https://vinahentai.love/danh-sach?page=1&sort=updatedAt")
        );
    }

    #[test]
    fn keeps_unicode_in_relative_links() {
        assert_eq!(
            strip_domain("https://vinahentai.love/truyen-hentai/gai-du-con-x-wibu-đut-can-tri"),
            "/truyen-hentai/gai-du-con-x-wibu-đut-can-tri"
        );
        assert_eq!(
            strip_domain("/truyen-hentai/sextoy-ket-noi-khong-day"),
            "/truyen-hentai/sextoy-ket-noi-khong-day"
        );
        let base = Url::parse("https://vinahentai.love/danh-sach/").unwrap();
        assert_eq!(
            base.origin().ascii_serialization(),
            "https://vinahentai.love"
        );
    }
}
