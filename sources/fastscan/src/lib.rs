#[cfg(target_arch = "wasm32")]
mod wasm;

mod parse;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, RateLimit, Request, Response};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::parse::{
    breadcrumb_detail, is_detail_path, parse_chapters, parse_listing, parse_manga_details,
    parse_page_urls,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const DEFAULT_BASE_URL: &str = "https://fastscan.org";
const SOURCE_ID: i64 = 4_353_548_193_024_198_457;
const PREF_BASE_URL: &str = "overrideBaseUrl";
const MIN_CHAPTER_POSITION: i32 = 0;
const STATUS_POSITION: i32 = 1;
const SORT_POSITION: i32 = 2;
const MIN_CHAPTER_OPTIONS: &[(&str, &str)] = &[
    ("> 0", "0"),
    (">= 50", "50"),
    (">= 100", "100"),
    (">= 200", "200"),
    (">= 300", "300"),
    (">= 400", "400"),
    (">= 500", "500"),
];
const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Tất cả", "0"),
    ("Đang tiến hành", "1"),
    ("Hoàn thành", "2"),
];
const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Ngày đăng giảm dần", "0"),
    ("Ngày đăng tăng dần", "1"),
    ("Ngày cập nhật giảm dần", "2"),
    ("Ngày cập nhật tăng dần", "3"),
    ("Lượt xem giảm dần", "4"),
    ("Lượt xem tăng dần", "5"),
];

pub struct Fastscan {
    info: SourceInfo,
    net: Net,
    rate: RateLimit,
    base: Mutex<String>,
    genres: Mutex<Vec<(String, String)>>,
}

impl Fastscan {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "FastScan".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("FastScan ({})", lang.to_uppercase()),
                base_url: Some(DEFAULT_BASE_URL.to_owned()),
                home_url: Some(DEFAULT_BASE_URL.to_owned()),
            },
            net,
            rate: RateLimit::default(),
            genres: Mutex::default(),
            base: Mutex::new(DEFAULT_BASE_URL.to_owned()),
        }
    }

    fn base(&self) -> String {
        self.base
            .lock()
            .map_or_else(|_| DEFAULT_BASE_URL.to_owned(), |guard| guard.clone())
    }

    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        if !matches!(self.net, Net::Tape(_)) {
            self.rate.wait(3, 1);
        }
        self.net.send(request).await?.success()
    }

    async fn document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.send(Request::get(url)).await?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn manga_list(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.document(url.as_str()).await?;
        parse_listing(&doc, &base)
    }

    async fn genres(&self) -> Vec<(String, String)> {
        if let Ok(cache) = self.genres.lock()
            && !cache.is_empty()
        {
            return cache.clone();
        }
        let base = self.base();
        let Ok((doc, _)) = self
            .document(&format!("{}/", base.trim_end_matches('/')))
            .await
        else {
            return Vec::new();
        };
        let genres = parse::genres(&doc).unwrap_or_default();
        if self.base() == base
            && let Ok(mut cache) = self.genres.lock()
        {
            cache.clone_from(&genres);
        }
        genres
    }

    async fn advanced(
        &self,
        page: i32,
        category: &str,
        status: &str,
        min_chapter: &str,
        sort: &str,
    ) -> Result<MangasPage, SourceError> {
        let url = site_url(
            &self.base(),
            &["tim-kiem-nang-cao"],
            &[
                ("category", category.to_owned()),
                ("notcategory", String::new()),
                ("status", status.to_owned()),
                ("minchapter", min_chapter.to_owned()),
                ("sort", sort.to_owned()),
                ("page", page.to_string()),
            ],
        )?;
        self.manga_list(&url).await
    }

    async fn update_from(&self, path: &str) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.document(&format!("{}{path}", self.base())).await?;
        let manga = parse_manga_details(&doc, &base, path)?;
        let chapters = parse_chapters(&doc, &base)?;
        Ok(MangaUpdate {
            manga: SManga {
                initialized: true,
                ..manga
            },
            chapters,
            related: None,
        })
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let site_host = Url::parse(&self.base())
            .map_err(|error| SourceError::Other(error.to_string()))?
            .host_str()
            .map(str::to_owned);
        if url.host_str().map(str::to_owned) != site_host {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
        let detail = if segments
            .get(1)
            .is_some_and(|segment| segment.starts_with("chuong-"))
        {
            let (doc, base) = self.document(url.as_str()).await?;
            match breadcrumb_detail(&doc, &base)? {
                Some(detail) => detail,
                None => return Ok(None),
            }
        } else {
            url.clone()
        };
        if !is_detail_path(detail.path()) {
            return Ok(None);
        }
        let path = detail.path().to_owned();
        Ok(Some(self.update_from(&path).await?.manga))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.send(Request::get(url)).await?.into_fetched())
    }

    fn preferences_list(&self) -> Vec<Preference> {
        let current = self.base();
        vec![Preference::EditTextPreference {
            key: Some(PREF_BASE_URL.to_owned()),
            title: Some("Tên miền tự chọn".to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(DEFAULT_BASE_URL.to_owned()),
            dialog_title: Some("Tên miền tự chọn".to_owned()),
            dialog_message: Some("Bỏ trống để sử dụng giá trị mặc định".to_owned()),
            text: None,
        }]
    }
}

fn site_url(base: &str, path: &[&str], query: &[(&str, String)]) -> Result<Url, SourceError> {
    let mut url = Url::parse(base).map_err(|error| SourceError::Other(error.to_string()))?;
    url.path_segments_mut()
        .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?
        .extend(path);
    if !query.is_empty() {
        url.query_pairs_mut()
            .extend_pairs(query.iter().map(|(key, value)| (*key, value.as_str())));
        if let Some(encoded) = url.query().map(|query| query.replace('+', "%20")) {
            url.set_query(Some(&encoded));
        }
    }
    Ok(url)
}

fn selected(
    filters: &[FilterChange],
    position: i32,
    options: &[(&'static str, &'static str)],
) -> &'static str {
    let index = filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    options.get(index).map_or("0", |(_, value)| *value)
}

fn select_filter(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

fn filter_list() -> Vec<Filter> {
    vec![
        select_filter("Số lượng chương", MIN_CHAPTER_OPTIONS),
        select_filter("Tình trạng", STATUS_OPTIONS),
        select_filter("Sắp xếp", SORT_OPTIONS),
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        },
    ]
}

fn absolute_url(query: &str) -> Option<Url> {
    Url::parse(query.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

#[async_trait]
impl Source for Fastscan {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let loaded = self.genres.lock().is_ok_and(|cache| !cache.is_empty());
        let genres = self.genres().await;
        let mut filters = filter_list();
        if loaded && !genres.is_empty() {
            filters.truncate(3);
            let mut values = vec!["Tất cả".to_owned()];
            values.extend(genres.into_iter().map(|(name, _)| name));
            filters.insert(
                0,
                Filter::Select {
                    name: "Thể loại truyện".to_owned(),
                    values,
                    default: 0,
                },
            );
        }
        Ok(filters)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences_list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(text) = value
            && let Ok(mut guard) = self.base.lock()
        {
            if let Ok(mut cache) = self.genres.lock() {
                cache.clear();
            }
            let trimmed = text.trim();
            *guard = if trimmed.is_empty() {
                DEFAULT_BASE_URL.to_owned()
            } else {
                trimmed.to_owned()
            };
        }
        Ok(self.preferences_list())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.advanced(page, "", "0", "0", "4").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.advanced(page, "", "0", "0", "0").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            let mangas = self.manga_by_url(&url).await?;
            return Ok(MangasPage {
                mangas: mangas.into_iter().collect(),
                has_next_page: false,
            });
        }
        if !query.trim().is_empty() {
            let url = site_url(
                &self.base(),
                &["tim-kiem"],
                &[("q", query.to_owned()), ("page", page.to_string())],
            )?;
            return self.manga_list(&url).await;
        }
        let genres = if filters.is_empty() {
            Vec::new()
        } else {
            self.genres().await
        };
        let offset = i32::from(!genres.is_empty());
        let category = filters
            .iter()
            .rev()
            .find(|c| c.position == 0)
            .and_then(|c| c.select_state)
            .and_then(|v| usize::try_from(v).ok())
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| genres.get(i))
            .map_or("", |(_, id)| id.as_str());
        let min_chapter = selected(filters, MIN_CHAPTER_POSITION + offset, MIN_CHAPTER_OPTIONS);
        let status = selected(filters, STATUS_POSITION + offset, STATUS_OPTIONS);
        let sort = selected(filters, SORT_POSITION + offset, SORT_OPTIONS);
        self.advanced(page, category, status, min_chapter, sort)
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.update_from(&manga.url).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.base();
        let manga_url = manga.map(|manga| format!("{base}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self
            .document(&format!("{}{}", self.base(), chapter.url))
            .await?;
        Ok(parse_page_urls(&doc, &base)?
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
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
        let url = self.image_url(page).await?;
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
