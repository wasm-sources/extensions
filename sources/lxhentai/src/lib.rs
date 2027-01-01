use ext_common::api::TriState;
mod fetch;
mod parse;
mod reader;
use fetch::Fetch;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo, WebView,
};

use ext_common::{Net, RateLimit, Request, Response};
use percent_encoding::percent_decode_str;
use url::Url;

const NAME: &str = "LXManga";
const BASE: &str = "https://lxmanga.top";
pub struct LXManga {
    info: SourceInfo,
    net: Net,
    webview: Arc<dyn WebView>,
    limit: RateLimit,
    base: std::sync::RwLock<String>,
    genres: tokio::sync::Mutex<Option<Vec<(String, String)>>>,
    site_key: std::sync::Mutex<String>,
}

fn decoded(value: &str) -> std::borrow::Cow<'_, str> {
    percent_decode_str(value).decode_utf8_lossy()
}

impl LXManga {
    #[must_use]
    pub fn new(net: Net, webview: Arc<dyn WebView>) -> Self {
        Self {
            info: SourceInfo {
                id: 6_495_630_445_796_108_150,
                name: NAME.into(),
                lang: "vi".into(),
                display_name: format!("{NAME} (VI)"),
                supports_latest: true,
                is_configurable: true,
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
            net,
            webview,
            limit: RateLimit::default(),
            base: BASE.to_owned().into(),
            genres: tokio::sync::Mutex::new(None),
            site_key: String::new().into(),
        }
    }

    async fn get(&self, url: &str, kind: Fetch) -> Result<Response, SourceError> {
        self.send(kind.request(url, &self.base())?).await?.success()
    }

    async fn send(&self, req: Request) -> Result<Response, SourceError> {
        if matches!(self.net, Net::Host(_)) {
            self.limit.wait(3, 1);
        }
        self.net.send(req).await
    }

    async fn details(&self, manga: SManga) -> Result<MangaUpdate, SourceError> {
        let response = self
            .get(&format!("{}{}", self.base(), manga.url), Fetch::Document)
            .await?;
        parse::update(manga, &response)
    }

    async fn by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let Some(path) = self.manga_path(url) else {
            return Ok(None);
        };
        let update = self
            .details(SManga {
                url: path,
                ..SManga::default()
            })
            .await?;
        Ok(Some(update.manga))
    }
}

#[async_trait]
impl Source for LXManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, "", &[], "-views").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, "", &[], SORT[0].1).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let query = query.trim();
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return Ok(MangasPage {
                mangas: self.by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        self.list(page, query, filters, selection(filters, 1, SORT))
            .await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut f = vec![];
        for (name, options) in [("Tìm theo", SEARCH), ("Sắp xếp", SORT)] {
            f.push(Filter::Select {
                name: name.into(),
                values: options.iter().map(|o| o.0.into()).collect(),
                default: 0,
            });
        }
        f.push(Filter::Group {
            name: "Tình trạng".into(),
            filters: STATUS
                .iter()
                .map(|o| Filter::CheckBox {
                    name: o.0.into(),
                    default: true,
                })
                .collect(),
        });
        f.push(Filter::Separator {
            name: String::new(),
        });
        let mut cache = self.genres.lock().await;
        if let Some(genres) = cache.as_ref().filter(|g| !g.is_empty()) {
            f.push(Filter::Header {
                name: "Thể loại: Nhấn 1 lần để bao gồm, nhấn 2 lần để loại trừ".into(),
            });
            f.push(Filter::Group {
                name: "Thể loại".into(),
                filters: genres
                    .iter()
                    .map(|(name, _)| Filter::TriState {
                        name: name.clone(),
                        default: TriState::Ignore,
                    })
                    .collect(),
            });
        } else {
            f.push(Filter::Header {
                name: "Tap 'Reset' to load filters".into(),
            });
            if let Ok(r) = self
                .get(&format!("{}/tim-kiem", self.base()), Fetch::Document)
                .await
            {
                *cache = Some(parse::genres(&r.text())?);
            }
        }
        drop(cache);
        Ok(f)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _: Vec<SChapter>,
        _: bool,
        _: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.details(manga).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|m| format!("{}{}", self.base(), m.url)),
            chapters
                .iter()
                .map(|c| Some(format!("{}{}", self.base(), c.url)))
                .collect(),
        ))
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(Url::parse(url).is_ok_and(|url| self.manga_path(&url).is_some()))
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let url = Url::parse(url).map_err(|_error| SourceError::NotFound)?;
        let manga = self.by_url(&url).await?.ok_or(SourceError::NotFound)?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.pages(&chapter.url).await
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let (chapter, token) = page.url.split_once('#').unwrap_or((&page.url, ""));
        let base = self.base();
        let mut req = Fetch::Image
            .request(&self.image_url(page).await?, &base)?
            .header("Token", if token.is_empty() { "x" } else { token })
            .header("Origin", &base);
        if req.url.starts_with(&format!("{base}/")) {
            for (k, v) in &mut req.headers {
                if k == "Referer" {
                    chapter.clone_into(v);
                }
            }
        }
        let image = self.send(req).await?.success()?.into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(image)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url, Fetch::Image).await?.into_fetched())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::EditTextPreference {
            key: Some("overrideBaseUrl".into()),
            title: Some("Tên miền tự chọn".into()),
            summary: Some(self.base()),
            visible: true,
            enabled: true,
            current_value: Some(self.base()),
            default: Some(BASE.into()),
            dialog_title: Some("Tên miền tự chọn".into()),
            dialog_message: Some("Bỏ trống để sử dụng giá trị mặc định".into()),
            text: None,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let (0, PrefValue::Text(value)) = (position, value) {
            let value = value.trim().trim_end_matches('/');
            let value = if value.is_empty() { BASE } else { value };
            if !Url::parse(value)
                .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
            {
                return Err(SourceError::Other("Invalid URL".into()));
            }
            value.clone_into(
                &mut self
                    .base
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            );
            *self.genres.lock().await = None;
            self.site_key
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clear();
        }
        self.preferences().await
    }
}
const SEARCH: &[(&str, &str)] = &[
    ("Tên truyện", "name"),
    ("Tác giả", "artist"),
    ("Doujinshi", "doujinshi"),
];
const SORT: &[(&str, &str); 6] = &[
    ("Mới cập nhật", "-updated_at"),
    ("Mới nhất", "-created_at"),
    ("Cũ nhất", "created_at"),
    ("Xem nhiều", "-views"),
    ("A-Z", "name"),
    ("Z-A", "-name"),
];
const STATUS: &[(&str, &str)] = &[
    ("Đang tiến hành", "ongoing"),
    ("Hoàn thành", "completed"),
    ("Tạm dừng", "paused"),
];
fn selection(
    filters: &[FilterChange],
    index: i32,
    options: &[(&str, &'static str)],
) -> &'static str {
    filters
        .iter()
        .rev()
        .find(|f| f.position == index)
        .and_then(|f| usize::try_from(f.select_state?).ok())
        .and_then(|i| options.get(i))
        .or_else(|| options.first())
        .map_or("", |pair| pair.1)
}

fn group(filters: &[FilterChange], pos: i32, index: usize) -> Option<&FilterChange> {
    filters
        .iter()
        .rev()
        .filter(|f| f.position == pos)
        .filter_map(|f| f.group_change.as_deref())
        .find(|f| usize::try_from(f.position) == Ok(index))
}

impl LXManga {
    fn base(&self) -> String {
        self.base
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn manga_path(&self, url: &Url) -> Option<String> {
        if url.host_str() != Url::parse(&self.base()).ok()?.host_str()
            || !matches!(url.scheme(), "http" | "https")
        {
            return None;
        }
        let mut parts = url.path_segments()?.map(decoded);
        if parts.next()? != "truyen" {
            return None;
        }
        Some(format!(
            "/truyen/{}",
            parts.next().filter(|s| !s.is_empty())?
        ))
    }

    async fn list(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
        sort: &str,
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{}/tim-kiem", self.base()))
            .map_err(|e| SourceError::Other(e.to_string()))?;
        url.query_pairs_mut()
            .append_pair("sort", sort)
            .append_pair("page", &page.to_string());
        if !query.is_empty() {
            url.query_pairs_mut()
                .append_pair(&format!("filter[{}]", selection(filters, 0, SEARCH)), query);
        }
        let statuses = STATUS
            .iter()
            .enumerate()
            .filter(|(i, _)| {
                group(filters, 2, *i)
                    .and_then(|c| c.check_box_state)
                    .unwrap_or(true)
            })
            .map(|(_, o)| o.1)
            .collect::<Vec<_>>();
        if !statuses.is_empty() {
            url.query_pairs_mut()
                .append_pair("filter[status]", &statuses.join(","));
        }
        if filters.iter().any(|f| f.position == 5) {
            let mut cache = self.genres.lock().await;
            if cache.is_none() {
                *cache = Some(parse::genres(
                    &self
                        .get(&format!("{}/tim-kiem", self.base()), Fetch::Document)
                        .await?
                        .text(),
                )?);
            }
            for (state, key) in [
                (TriState::Include, "accept_genres"),
                (TriState::Exclude, "reject_genres"),
            ] {
                let slugs = cache
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| group(filters, 5, *i).and_then(|c| c.tri_state) == Some(state))
                    .map(|(_, o)| o.1.as_str())
                    .collect::<Vec<_>>();
                if !slugs.is_empty() {
                    url.query_pairs_mut()
                        .append_pair(&format!("filter[{key}]"), &slugs.join(","));
                }
            }
            drop(cache);
        }
        parse::list(
            &self
                .get(&url.as_str().replace('+', "%20"), Fetch::Document)
                .await?,
        )
    }
}
