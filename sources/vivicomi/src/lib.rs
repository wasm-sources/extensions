mod parse;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Mutex;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, RateLimit, Request};
use parse::GenreOption;
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

const SOURCE_ID: i64 = 7_034_813_677_623_391_958;
const SOURCE_NAME: &str = "ViViComi";
const SOURCE_LANG: &str = "vi";
const DEFAULT_BASE_URL: &str = "https://vivicomi21.info";
const PREF_OVERRIDE_BASE_URL: &str = "overrideBaseUrl";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const OLD_IMAGE_HOSTS: &[&str] = &["imgvip.site", "anhtruyen.site", "imgmoi.store"];
const FALLBACK_IMAGE_HOST: &str = "imgx.online";

const LIST_OPTIONS: &[(&str, &str)] = &[
    ("Xem nhiều", "danh-sach/xem-nhieu"),
    ("Mới cập nhật", "danh-sach/truyen-moi-cap-nhat"),
    ("Mới đăng", "danh-sach/truyen-tranh-moi"),
    ("Trọn bộ", "danh-sach/tron-bo"),
];

pub struct ViViComi {
    info: SourceInfo,
    net: Net,
    rate_limit: RateLimit,
    base_url: Mutex<String>,
    genres: Mutex<Option<Vec<GenreOption>>>,
}

#[must_use]
pub fn create(net: Net) -> ViViComi {
    ViViComi {
        info: SourceInfo {
            id: SOURCE_ID,
            name: SOURCE_NAME.to_owned(),
            lang: SOURCE_LANG.to_owned(),
            supports_latest: true,
            is_configurable: true,
            display_name: format!("{SOURCE_NAME} ({})", SOURCE_LANG.to_ascii_uppercase()),
            base_url: Some(DEFAULT_BASE_URL.to_owned()),
            home_url: Some(DEFAULT_BASE_URL.to_owned()),
        },
        net,
        rate_limit: RateLimit::default(),
        base_url: Mutex::new(DEFAULT_BASE_URL.to_owned()),
        genres: Mutex::new(None),
    }
}

impl ViViComi {
    fn base(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| DEFAULT_BASE_URL.to_owned(), |guard| guard.clone())
    }

    fn base_parsed(&self) -> Result<Url, SourceError> {
        let raw = self.base();
        Url::parse(&raw)
            .map_err(|error| SourceError::Other(format!("invalid base url {raw}: {error}")))
    }

    fn loaded_genres(&self) -> Option<Vec<GenreOption>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_genres(&self) -> Result<Vec<GenreOption>, SourceError> {
        if let Some(cached) = self.loaded_genres() {
            return Ok(cached);
        }
        let url = format!("{}/the-loai", self.base());
        let (document, _) = self.get_document(&url).await?;
        let parsed = parse::parse_genres(&document)?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(parsed.clone());
        }
        Ok(parsed)
    }

    async fn send(&self, request: Request) -> Result<ext_common::Response, SourceError> {
        if matches!(self.net, Net::Host(_)) {
            self.rate_limit.wait(3, 1);
        }
        self.net.send(request).await
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.send(Request::get(url)).await?.success()?;
        let final_url = if response.url.is_empty() {
            url.to_owned()
        } else {
            response.url.clone()
        };
        let body = response.text();
        let document = Html::parse_document(&body);
        let base = parse::document_base(&document, &final_url)?;
        Ok((document, base))
    }

    async fn fetch_manga_list(
        &self,
        path: &str,
        page: i32,
        query: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let mut url = self.base_parsed()?;
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?;
            for segment in path.split('/').filter(|part| !part.is_empty()) {
                segments.push(segment);
            }
        }
        {
            let mut pairs = url.query_pairs_mut();
            if let Some(keyword) = query {
                pairs.append_pair("keyword", keyword);
            }
            pairs.append_pair("page", &page.to_string());
        }
        let (document, base) = self.get_document(url.as_str()).await?;
        parse::parse_manga_list(&document, &base, &self.base())
    }

    fn host_without_digits(url: &Url) -> Option<String> {
        url.host_str()
            .map(|host| host.chars().filter(|ch| !ch.is_ascii_digit()).collect())
    }

    fn fallback_image_url(url: &str) -> Option<String> {
        let mut parsed = Url::parse(url).ok()?;
        let host = parsed.host_str()?;
        if !OLD_IMAGE_HOSTS.contains(&host) {
            return None;
        }
        parsed.set_host(Some(FALLBACK_IMAGE_HOST)).ok()?;
        Some(parsed.into())
    }

    pub async fn related_manga(&self, manga: &SManga) -> Result<Vec<SManga>, SourceError> {
        let url = format!("{}{}", self.base(), manga.url);
        let (document, base) = self.get_document(&url).await?;
        parse::parse_related(&document, &base, &self.base())
    }
}

#[async_trait]
impl Source for ViViComi {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let first = self.loaded_genres().is_none();
        let _preload = self.load_genres().await;
        let mut out = vec![
            Filter::Header {
                name: "Tìm theo tên sẽ bỏ qua các bộ lọc".to_owned(),
            },
            Filter::Header {
                name: "Chọn thể loại sẽ bỏ qua danh sách".to_owned(),
            },
        ];
        if !first && let Some(genres) = self.loaded_genres() {
            let mut values = Vec::with_capacity(genres.len() + 1);
            values.push("Tất cả".to_owned());
            for genre in genres {
                values.push(genre.name);
            }
            out.push(Filter::Select {
                name: "Thể loại".to_owned(),
                values,
                default: 0,
            });
        }
        out.push(Filter::Select {
            name: "Danh sách".to_owned(),
            values: LIST_OPTIONS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        });
        if first {
            out.push(Filter::Separator {
                name: String::new(),
            });
            out.push(Filter::Header {
                name: FILTER_HINT.to_owned(),
            });
        }
        Ok(out)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let current = self.base();
        Ok(vec![Preference::EditTextPreference {
            key: Some(PREF_OVERRIDE_BASE_URL.to_owned()),
            title: Some("Tên miền tự chọn".to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(DEFAULT_BASE_URL.to_owned()),
            dialog_title: Some("Tên miền tự chọn".to_owned()),
            dialog_message: Some("Bỏ trống để sử dụng giá trị mặc định".to_owned()),
            text: None,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let (0, PrefValue::Text(text)) = (position, value) {
            let trimmed = text.trim();
            let next = if trimmed.is_empty() {
                Some(DEFAULT_BASE_URL.to_owned())
            } else {
                Url::parse(trimmed)
                    .ok()
                    .filter(|u| matches!(u.scheme(), "http" | "https"))
                    .map(|u| u.as_str().trim_end_matches('/').to_owned())
            };
            if let Some(next_base) = next
                && let Ok(mut guard) = self.base_url.lock()
            {
                *guard = next_base;
            }
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_manga_list("danh-sach/xem-nhieu", page, None)
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_manga_list("danh-sach/truyen-moi-cap-nhat", page, None)
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            return self
                .fetch_manga_list("tim-kiem-nang-cao", page, Some(trimmed))
                .await;
        }
        let genres = self.load_genres().await.ok();
        let has_genres = genres.is_some();
        let mut genre_idx: usize = 0;
        let mut list_idx: usize = 0;
        for change in filters {
            if let Some(state) = change.select_state
                && let Ok(idx) = usize::try_from(state)
            {
                if has_genres {
                    match change.position {
                        2 => genre_idx = idx,
                        3 => list_idx = idx,
                        _ => {}
                    }
                } else if change.position == 2 {
                    list_idx = idx;
                }
            }
        }
        if let Some(list) = genres.as_ref()
            && genre_idx > 0
            && let Some(option) = list.get(genre_idx - 1)
        {
            return self.fetch_manga_list(&option.path, page, None).await;
        }
        let path = LIST_OPTIONS
            .get(list_idx)
            .map_or("danh-sach/xem-nhieu", |entry| entry.1);
        self.fetch_manga_list(path, page, None).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let base_url = self.base();
        let url = format!("{base_url}{}", manga.url);
        let (document, doc_base) = self.get_document(&url).await?;
        let updated_manga = if fetch_details {
            parse::parse_details(&manga.url, &document, &base_url)?
        } else {
            manga
        };
        let updated_chapters = if fetch_chapters {
            parse::parse_chapters(&document, &doc_base)?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.base();
        let manga_url = manga.map(|entry| format!("{base}{}", entry.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{}{}", self.base(), chapter.url);
        let (document, base) = self.get_document(&url).await?;
        parse::parse_pages(&document, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_thumbnail(&url).await?;
        if let Some(tx) = progress {
            let _sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        let response = self.send(Request::get(url)).await?;
        if (200..300).contains(&response.code) {
            return Ok(response.into_fetched());
        }
        if let Some(fallback_url) = Self::fallback_image_url(url) {
            return Ok(self
                .send(Request::get(fallback_url))
                .await?
                .success()?
                .into_fetched());
        }
        Err(SourceError::Http {
            code: response.code,
        })
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Ok(false);
        };
        let Ok(base) = self.base_parsed() else {
            return Ok(false);
        };
        Ok(Self::host_without_digits(&parsed) == Self::host_without_digits(&base))
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let parsed = Url::parse(url).ok().ok_or(SourceError::NotFound)?;
        let base = self.base_parsed().ok().ok_or(SourceError::NotFound)?;
        if Self::host_without_digits(&parsed) != Self::host_without_digits(&base) {
            return Err(SourceError::NotFound);
        }
        let slug = parse::match_series_slug(parsed.path()).ok_or(SourceError::NotFound)?;
        let base_url = self.base();
        let target = format!("{base_url}/{slug}");
        let (document, final_url) = self.get_document(&target).await?;
        let canonical_slug = final_url
            .path_segments()
            .and_then(|mut segs| segs.next())
            .filter(|seg| !seg.is_empty())
            .ok_or(SourceError::NotFound)?;
        let canonical_path = format!("/{canonical_slug}");
        let manga = parse::parse_details(&canonical_path, &document, &base_url)?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }
}
