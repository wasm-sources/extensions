mod dates;
mod dto;
mod filters;
mod html;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Mutex;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dates::parse_chapter_date;
use crate::dto::{ChaptersAjaxResponseDto, FilterOption, SearchAjaxResponseDto};
use crate::filters::{SearchState, build_filters};
use crate::html::{
    abs_url, doc_base_url, extract_image_url, form_encode, jsoup_text, parse_fragment,
    query_encode, selector, strip_domain,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const DEFAULT_BASE_URL: &str = "https://truyentvn.net";
const PREF_OVERRIDE_BASE_URL: &str = "overrideBaseUrl";
const CUSTOM_URL_TITLE: &str = "Tên miền tự chọn";
const CUSTOM_URL_MESSAGE: &str = "Bỏ trống để sử dụng giá trị mặc định";

const SOURCE_ID: i64 = 3_322_517_246_209_230_294;
const AJAX_PATH: &str = "/wp-admin/admin-ajax.php";
const LATEST_PATH: &str = "/moi-cap-nhat";
const POPULAR_PATH: &str = "/xem-nhieu-nhat";
const CHAPTER_ORDER_NEWEST: &str = "newest_first";
const CHAPTERS_PER_PAGE: i32 = 16;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const MANGA_ID_MEMO: &str = "mangaId";

const UNKNOWN_STATUS: i32 = 0;
const ONGOING_STATUS: i32 = 1;
const COMPLETED_STATUS: i32 = 2;

static CHAPTER_PAGE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"data-page="(\d+)""#).ok());
static GENRE_DATA_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"window\.advancedSearchGenres\s*=\s*(\[.*?])\s*;").ok());

pub struct TruyenTVN {
    info: SourceInfo,
    net: Net,
    now: Clock,
    base_url: Mutex<String>,
    filter_data: Mutex<Option<FilterData>>,
}

#[derive(Clone)]
struct FilterData {
    categories: Vec<FilterOption>,
    genres: Vec<FilterOption>,
}

impl TruyenTVN {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "TruyenTVN".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: "TruyenTVN (VI)".to_owned(),
                base_url: Some(DEFAULT_BASE_URL.to_owned()),
                home_url: Some(DEFAULT_BASE_URL.to_owned()),
            },
            net,
            now,
            base_url: Mutex::new(DEFAULT_BASE_URL.to_owned()),
            filter_data: Mutex::new(None),
        }
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.base_url();
        vec![Preference::EditTextPreference {
            key: Some(PREF_OVERRIDE_BASE_URL.to_owned()),
            title: Some(CUSTOM_URL_TITLE.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(DEFAULT_BASE_URL.to_owned()),
            dialog_title: Some(CUSTOM_URL_TITLE.to_owned()),
            dialog_message: Some(CUSTOM_URL_MESSAGE.to_owned()),
            text: None,
        }]
    }

    fn base_url(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| DEFAULT_BASE_URL.to_owned(), |url| url.clone())
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn post_form(&self, body: String) -> Result<Vec<u8>, SourceError> {
        let request = Request::post(format!("{}{AJAX_PATH}", self.base_url()), body.into_bytes())
            .header("X-Requested-With", "XMLHttpRequest")
            .header(
                "Content-Type",
                "application/x-www-form-urlencoded; charset=UTF-8",
            );
        Ok(self.net.send(request).await?.success()?.body)
    }

    async fn parse_page(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_document(url).await?;
        parse_manga_page(&doc, &base)
    }

    fn ajax_search_body(query: &str) -> String {
        format!(
            "action=baka_ajax&type=search_series&q={}",
            form_encode(query)
        )
    }

    async fn search_page(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            let body = self.post_form(Self::ajax_search_body(query)).await?;
            let dto: SearchAjaxResponseDto = serde_json::from_slice(&body)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            let mangas = dto
                .series()
                .into_iter()
                .map(|series| SManga {
                    url: strip_domain(&series.url),
                    title: Some(series.title),
                    thumbnail_url: series.thumbnail,
                    ..SManga::default()
                })
                .collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let data = self.filter_data().await?;
        let (categories, genres) = data.as_ref().map_or((&[][..], &[][..]), |data| {
            (&data.categories[..], &data.genres[..])
        });
        let category_values: Vec<String> = std::iter::once(String::new())
            .chain(categories.iter().map(|option| option.slug.clone()))
            .collect();
        let state = SearchState::from_changes(changes, genres.len());
        let path = if page > 1 {
            format!("/advanced-search/page/{page}")
        } else {
            "/advanced-search".to_owned()
        };
        let mut url = format!("{}{path}", self.base_url());
        let pairs = state.pairs(&category_values, genres);
        if !pairs.is_empty() {
            url.push('?');
            url.push_str(
                &pairs
                    .iter()
                    .map(|(name, value)| format!("{name}={}", query_encode(value)))
                    .collect::<Vec<_>>()
                    .join("&"),
            );
        }
        self.parse_page(url).await
    }

    async fn filter_data(&self) -> Result<Option<FilterData>, SourceError> {
        if let Ok(guard) = self.filter_data.lock()
            && let Some(data) = guard.as_ref()
        {
            return Ok(Some(data.clone()));
        }
        let (doc, _) = self
            .get_document(format!("{}/advanced-search", self.base_url()))
            .await?;
        let data = parse_filter_data(&doc)?;
        if let Ok(mut guard) = self.filter_data.lock() {
            *guard = Some(data.clone());
        }
        Ok(Some(data))
    }

    async fn fetch_first_chapter_thumbnail(
        &self,
        parent_id: &str,
    ) -> Result<Option<String>, SourceError> {
        let Some(data) = self.fetch_chapter_page(parent_id, 1, 1).await? else {
            return Ok(None);
        };
        let Some(html) = data.html else {
            return Ok(None);
        };
        let fragment = parse_fragment(&html);
        let base =
            Url::parse(DEFAULT_BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(fragment
            .select(&selector("div.comic-card img")?)
            .next()
            .map(|image| extract_image_url(&base, image)))
    }

    async fn fetch_chapters(&self, parent_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let Some(first_page) = self
            .fetch_chapter_page(parent_id, 1, CHAPTERS_PER_PAGE)
            .await?
        else {
            return Ok(Vec::new());
        };
        let mut html_pages = Vec::new();
        let total_pages = total_chapter_pages(first_page.pagination.as_deref());
        if let Some(html) = first_page.html {
            html_pages.push(html);
        }
        for page in 2..=total_pages {
            if let Some(page) = self
                .fetch_chapter_page(parent_id, page, CHAPTERS_PER_PAGE)
                .await?
                && let Some(html) = page.html
            {
                html_pages.push(html);
            }
        }
        let base =
            Url::parse(DEFAULT_BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        let now = (self.now)();
        let mut chapters = Vec::new();
        for html in html_pages {
            let fragment = parse_fragment(&html);
            let title_sel = selector("h3")?;
            for element in fragment.select(&selector("div.comic-card > a[href]")?) {
                let name = match element.attr("title").filter(|title| !title.is_empty()) {
                    Some(title) => title.to_owned(),
                    None => element
                        .select(&title_sel)
                        .next()
                        .map_or_else(String::new, jsoup_text),
                };
                let date_text = element
                    .select(&selector(
                        "div.absolute.top-2.left-2 span, span.text-white",
                    )?)
                    .next()
                    .map(jsoup_text);
                chapters.push(SChapter {
                    url: strip_domain(&abs_url(&base, element, "href")),
                    name,
                    chapter_number: -1.0,
                    scanlator: None,
                    date_upload: parse_chapter_date(date_text.as_deref(), now),
                    memo: Map::new(),
                    ..Default::default()
                });
            }
        }
        Ok(chapters)
    }

    async fn fetch_chapter_page(
        &self,
        parent_id: &str,
        page: i32,
        per_page: i32,
    ) -> Result<Option<crate::dto::ChaptersAjaxDataDto>, SourceError> {
        let body = format!(
            "action=baka_ajax&type=load_chapters_paginated&parent_id={}&page={page}&order={CHAPTER_ORDER_NEWEST}&per_page={per_page}",
            form_encode(parent_id)
        );
        let bytes = self.post_form(body).await?;
        let dto: ChaptersAjaxResponseDto = serde_json::from_slice(&bytes)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(dto.data())
    }

    async fn fetch_details(
        &self,
        parts: DetailsParts,
        manga: &SManga,
        manga_id: Option<&str>,
    ) -> Result<SManga, SourceError> {
        let thumbnail_from_chapter = match manga_id {
            Some(id) => self.fetch_first_chapter_thumbnail(id).await?,
            None => None,
        };
        let mut memo = manga.memo.clone();
        if let Some(id) = manga_id {
            memo.insert(MANGA_ID_MEMO.to_owned(), Value::from(id));
        }
        Ok(SManga {
            url: manga.url.clone(),
            title: Some(parts.title),
            thumbnail_url: thumbnail_from_chapter.or(parts.fallback_thumbnail),
            author: parts.author,
            genre: Some(parts.genre),
            status: parts.status,
            genres: parts.genres,
            content_rating: parts
                .adult
                .then_some(ext_common::api::ContentRating::Adults),
            original_language: match parts.country.as_str() {
                "Nhật Bản" => Some("ja"),
                "Hàn Quốc" => Some("ko"),
                "Trung Quốc" => Some("zh"),
                "Việt Nam" => Some("vi"),
                _ => None,
            }
            .map(str::to_owned),
            extra_info: [("Quốc gia", Some(parts.country))]
                .into_iter()
                .filter_map(|(label, value)| {
                    Some(ext_common::api::ExtraInfo {
                        label: label.to_owned(),
                        value: value.filter(|v| !v.is_empty())?,
                    })
                })
                .collect(),
            description: parts.description,
            initialized: true,
            memo,
            ..SManga::default()
        })
    }
}

struct DetailsParts {
    country: String,
    adult: bool,
    genres: Vec<String>,
    title: String,
    genre: String,
    status: i32,
    description: Option<String>,
    author: Option<String>,
    fallback_thumbnail: Option<String>,
}

fn read_details(document: &Html, base: &Url) -> Result<DetailsParts, SourceError> {
    let title = document
        .select(&selector("h1")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let genres = document
        .select(&selector("#genres-tags-container a[href]")?)
        .map(jsoup_text)
        .collect::<Vec<_>>();
    let genre = genres.join(", ");
    let country = document
        .select(&selector("a[href*='/country/']")?)
        .next()
        .map_or_default(jsoup_text);
    let adult = document
        .select(&selector("#genres-tags-container span")?)
        .any(|s| jsoup_text(s).contains("+18"))
        || genres
            .iter()
            .any(|g| matches!(g.as_str(), "18+" | "Truyện Tranh 18+"));
    let status = parse_status(
        document
            .select(&selector("span:has(i[title='Trạng thái'])")?)
            .next()
            .map(jsoup_text)
            .as_deref(),
    );
    let description = document
        .select(&selector("#synopsisText")?)
        .next()
        .map(jsoup_text);
    let fallback_thumbnail = document
        .select(&selector("#ratingModalCover, #series-thumbnail img")?)
        .next()
        .map(|image| extract_image_url(base, image));
    Ok(DetailsParts {
        country,
        adult,
        genres,
        title,
        genre,
        status,
        description,
        author: parse_author(document),
        fallback_thumbnail,
    })
}

fn manga_id_from(document: &Html) -> Option<String> {
    document
        .select(&selector("input#post_manga_id").ok()?)
        .next()
        .and_then(|input| input.attr("value"))
        .map(str::to_owned)
}

fn parse_author(document: &Html) -> Option<String> {
    let preferred = document
        .select(&selector("span:has(i[title='Tác Giả']) > span").ok()?)
        .next()
        .map(jsoup_text)
        .filter(|text| !text.is_empty());
    preferred.or_else(|| {
        document
            .select(&selector("span:has(i[title='Tác Giả'])").ok()?)
            .next()
            .map(jsoup_text)
    })
}

fn parse_status(status_text: Option<&str>) -> i32 {
    let Some(status) = status_text else {
        return UNKNOWN_STATUS;
    };
    let status = status.to_lowercase();
    if status.contains("đang tiến hành") || status.contains("đang cập nhật") {
        ONGOING_STATUS
    } else if status.contains("hoàn thành") {
        COMPLETED_STATUS
    } else {
        UNKNOWN_STATUS
    }
}

fn total_chapter_pages(pagination: Option<&str>) -> i32 {
    let Some(html) = pagination.filter(|html| !html.trim().is_empty()) else {
        return 1;
    };
    CHAPTER_PAGE_RE.as_ref().map_or(1, |regex| {
        regex
            .captures_iter(html)
            .filter_map(|capture| capture.get(1))
            .filter_map(|value| value.as_str().parse::<i32>().ok())
            .max()
            .unwrap_or(1)
    })
}

fn parse_filter_data(document: &Html) -> Result<FilterData, SourceError> {
    let categories = document
        .select(&selector("select[name=category] option[value]")?)
        .filter_map(|option| {
            let slug = option.attr("value").filter(|value| !value.is_empty())?;
            Some(FilterOption {
                name: jsoup_text(option),
                slug: slug.to_owned(),
            })
        })
        .collect();
    let genres = document
        .select(&selector("script")?)
        .find(|script| {
            script
                .text()
                .collect::<String>()
                .contains("window.advancedSearchGenres")
        })
        .and_then(|script| {
            let data = script.text().collect::<String>();
            GENRE_DATA_RE
                .as_ref()?
                .captures(&data)
                .and_then(|capture| capture.get(1))
                .map(|value| value.as_str().to_owned())
        })
        .and_then(|json| serde_json::from_str::<Vec<FilterOption>>(&json).ok())
        .unwrap_or_default();
    Ok(FilterData { categories, genres })
}

fn parse_manga_page(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let mut seen = std::collections::HashSet::new();
    let mut mangas = Vec::new();
    for element in document.select(&selector("main div.comic-card > a[href]")?) {
        let manga = parse_manga_element(element, base)?;
        if seen.insert(manga.url.clone()) {
            mangas.push(manga);
        }
    }
    Ok(MangasPage {
        has_next_page: !mangas.is_empty(),
        mangas,
    })
}

fn parse_manga_element(element: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let title = match element.attr("title").filter(|title| !title.is_empty()) {
        Some(title) => title.to_owned(),
        None => match element
            .select(&selector("h3, img[alt]")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?
        {
            title_element if title_element.value().name() == "img" => {
                title_element.attr("alt").unwrap_or_default().to_owned()
            }
            title_element => jsoup_text(title_element),
        },
    };
    let thumbnail_url = element
        .select(&selector("img")?)
        .next()
        .map(|image| extract_image_url(base, image));
    Ok(SManga {
        url: strip_domain(&abs_url(base, element, "href")),
        title: Some(title),
        thumbnail_url,
        ..SManga::default()
    })
}

#[async_trait]
impl Source for TruyenTVN {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut filters = build_filters(None, None);
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
        Ok(filters)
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
            && let Ok(mut url) = self.base_url.lock()
        {
            let trimmed = text.trim();
            *url = if trimmed.is_empty() {
                DEFAULT_BASE_URL.to_owned()
            } else {
                Url::parse(trimmed).map_or_else(
                    |_| DEFAULT_BASE_URL.to_owned(),
                    |parsed| parsed.origin().ascii_serialization(),
                )
            };
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.parse_page(paged_url(&self.base_url(), POPULAR_PATH, page))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.parse_page(paged_url(&self.base_url(), LATEST_PATH, page))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.search_page(page, query, filters).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let cached_id = memo_manga_id(&manga);
        let details = if fetch_details || (fetch_chapters && cached_id.is_none()) {
            let (doc, base) = self
                .get_document(format!("{}{}", self.base_url(), manga.url))
                .await?;
            let fetched_id = manga_id_from(&doc);
            let parts = if fetch_details {
                Some(read_details(&doc, &base)?)
            } else {
                None
            };
            Some((parts, fetched_id))
        } else {
            None
        };
        let manga_id = cached_id
            .clone()
            .or_else(|| details.as_ref().and_then(|(_, id)| id.clone()));
        let mut updated = if fetch_details {
            let parts = details
                .and_then(|(parts, _)| parts)
                .ok_or_else(|| SourceError::Other("missing details".to_owned()))?;
            self.fetch_details(parts, &manga, manga_id.as_deref())
                .await?
        } else if let Some(id) = manga_id.as_deref().filter(|_| cached_id.is_none()) {
            let mut updated = manga.clone();
            updated
                .memo
                .insert(MANGA_ID_MEMO.to_owned(), Value::from(id));
            updated
        } else {
            manga.clone()
        };
        updated.initialized = true;
        let chapters = if fetch_chapters && let Some(id) = manga_id.as_deref() {
            self.fetch_chapters(id).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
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
        Ok((
            manga.map(|manga| format!("{base}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{base}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self
            .get_document(format!("{}{}", self.base_url(), chapter.url))
            .await?;
        let mut images: Vec<ElementRef<'_>> = doc
            .select(&selector("main.webtoon-mode img.page-image")?)
            .collect();
        if images.is_empty() {
            images = doc
                .select(&selector(
                    "#webtoonContainer img.page-image, #webtoonContainer img",
                )?)
                .collect();
        }
        Ok(images
            .into_iter()
            .enumerate()
            .filter_map(|(index, image)| {
                let url = extract_image_url(&base, image);
                if url.is_empty() {
                    return None;
                }
                Some(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(url),
                    music_key: None,
                })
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
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(&url))
            .await?
            .success()?
            .into_fetched();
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

fn memo_manga_id(manga: &SManga) -> Option<String> {
    manga
        .memo
        .get(MANGA_ID_MEMO)
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn paged_url(base: &str, path: &str, page: i32) -> String {
    if page > 1 {
        format!("{base}{path}/page/{page}")
    } else {
        format!("{base}{path}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_text_matches_the_kotlin_lists() {
        assert_eq!(parse_status(Some(" Đã HOàN THàNH ")), COMPLETED_STATUS);
        assert_eq!(parse_status(Some("đang tiến hành")), ONGOING_STATUS);
        assert_eq!(parse_status(Some("đang cập nhật")), ONGOING_STATUS);
        assert_eq!(parse_status(Some("khác")), UNKNOWN_STATUS);
        assert_eq!(parse_status(None), UNKNOWN_STATUS);
    }

    #[test]
    fn paged_urls_only_add_a_page_after_the_first() {
        assert_eq!(
            paged_url(DEFAULT_BASE_URL, "/xem-nhieu-nhat", 1),
            "https://truyentvn.net/xem-nhieu-nhat"
        );
        assert_eq!(
            paged_url(DEFAULT_BASE_URL, "/xem-nhieu-nhat", 2),
            "https://truyentvn.net/xem-nhieu-nhat/page/2"
        );
    }

    #[test]
    fn pagination_pages_use_the_largest_data_page() {
        let html = r#"<button data-page="1">1</button><button data-page="3">3</button>"#;
        assert_eq!(total_chapter_pages(Some(html)), 3);
        assert_eq!(total_chapter_pages(Some("   ")), 1);
        assert_eq!(total_chapter_pages(None), 1);
    }

    #[test]
    fn ajax_search_body_matches_the_form_body() {
        assert_eq!(
            TruyenTVN::ajax_search_body("love"),
            "action=baka_ajax&type=search_series&q=love"
        );
        assert_eq!(
            TruyenTVN::ajax_search_body("a b"),
            "action=baka_ajax&type=search_series&q=a+b"
        );
    }

    #[test]
    fn manga_id_memo_round_trips() {
        let mut manga = SManga::default();
        manga
            .memo
            .insert(MANGA_ID_MEMO.to_owned(), Value::from("42"));
        assert_eq!(memo_manga_id(&manga).as_deref(), Some("42"));
    }
}
