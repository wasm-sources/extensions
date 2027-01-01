mod date;
mod html;
mod parse;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::doc_base_url;
use crate::parse::{
    parse_chapters, parse_details, parse_genres, parse_manga_list, parse_pages, parse_popular,
    parse_readmore_url,
};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const FILTER_FETCH_HINT: &str = "Tap 'Reset' to load filters";
const PREF_OVERRIDE_BASE_URL: &str = "overrideBaseUrl";
const ORDER_BY_IDS: &[&str] = &["latest", "rating", "views", "new"];

struct Messages {
    filter_ignored_warning: &'static str,
    cannot_use_order_by_warning: &'static str,
    genre_filter_title: &'static str,
    genre_all: &'static str,
    genre_completed: &'static str,
    order_by_filter_title: &'static str,
    order_by_options: [&'static str; 4],
    custom_url_title: &'static str,
    custom_url_dialog_message: &'static str,
}

const MESSAGES_VI: Messages = Messages {
    filter_ignored_warning: "Không thể dùng chung với tìm kiếm bằng từ khoá",
    cannot_use_order_by_warning: "Không thể sắp xếp nếu chọn thể loại là \"Tất cả\" hoặc \"Hoàn thành\"",
    genre_filter_title: "Thể loại",
    genre_all: "Tất cả",
    genre_completed: "Hoàn thành",
    order_by_filter_title: "Sắp xếp theo",
    order_by_options: ["Mới nhất", "Đánh giá cao", "Xem nhiều", "Mới"],
    custom_url_title: "Tên miền tự chọn",
    custom_url_dialog_message: "Bỏ trống để sử dụng giá trị mặc định",
};

const MESSAGES_EN: Messages = Messages {
    filter_ignored_warning: "Ignored when using text search",
    cannot_use_order_by_warning: "Cannot use \"Order by\" filter when genre is \"All\" or \"Completed\"",
    genre_filter_title: "Genre",
    genre_all: "All",
    genre_completed: "Completed",
    order_by_filter_title: "Order by",
    order_by_options: ["Latest", "Rating", "Most views", "New"],
    custom_url_title: "Custom Base URL",
    custom_url_dialog_message: "Leave blank to use the default URL.",
};

pub struct ManhwaZ {
    config: Site,
    info: SourceInfo,
    net: Net,
    now: Clock,
    base_url: Mutex<String>,
    genres: Mutex<Option<Vec<(String, String)>>>,
}

impl ManhwaZ {
    #[must_use]
    pub fn new(config: Site, net: Net, now: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: config.custom_base_url,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        let base_url = Mutex::new(config.base_url.clone());
        Self {
            config,
            info,
            net,
            now,
            base_url,
            genres: Mutex::new(None),
        }
    }

    fn messages(&self) -> &'static Messages {
        if self.config.lang == "vi" {
            &MESSAGES_VI
        } else {
            &MESSAGES_EN
        }
    }

    fn current_base_url(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| self.config.base_url.clone(), |guard| guard.clone())
    }

    fn base(&self) -> Result<Url, SourceError> {
        let raw = self.current_base_url();
        Url::parse(&raw)
            .map_err(|error| SourceError::Other(format!("invalid base url {raw}: {error}")))
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.current_base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.current_base_url(), chapter.url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    fn cached_genres(&self) -> Option<Vec<(String, String)>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(genres);
        }
        let url = format!("{}/genre", self.current_base_url());
        let (doc, base) = self.get_doc(url).await?;
        let genres = parse_genres(
            &doc,
            &base,
            &self.config.genre_list_selector,
            self.config.has_quirk(Quirk::GenreMetaName),
        )?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Ok(genres)
    }

    fn build_filter_list(&self, fetched: Option<&[(String, String)]>) -> Vec<Filter> {
        let msg = self.messages();
        let mut genre_values = vec![msg.genre_all.to_owned(), msg.genre_completed.to_owned()];
        if let Some(genres) = fetched {
            genre_values.extend(genres.iter().map(|(name, _)| name.clone()));
        }
        vec![
            Filter::Header {
                name: msg.filter_ignored_warning.to_owned(),
            },
            Filter::Header {
                name: msg.cannot_use_order_by_warning.to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: msg.genre_filter_title.to_owned(),
                values: genre_values,
                default: 0,
            },
            Filter::Select {
                name: msg.order_by_filter_title.to_owned(),
                values: msg
                    .order_by_options
                    .iter()
                    .map(|opt| (*opt).to_owned())
                    .collect(),
                default: 0,
            },
        ]
    }

    async fn build_filters(&self) -> Vec<Filter> {
        if let Some(genres) = self.cached_genres() {
            return self.build_filter_list(Some(&genres));
        }
        let _preload = self.load_genres().await;
        let mut filters = self.build_filter_list(None);
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_FETCH_HINT.to_owned(),
        });
        filters
    }

    fn build_preferences(&self) -> Vec<Preference> {
        if !self.config.custom_base_url {
            return Vec::new();
        }
        let msg = self.messages();
        let current = self.current_base_url();
        vec![Preference::EditTextPreference {
            key: Some(PREF_OVERRIDE_BASE_URL.to_owned()),
            title: Some(msg.custom_url_title.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(self.config.base_url.clone()),
            dialog_title: Some(msg.custom_url_title.to_owned()),
            dialog_message: Some(msg.custom_url_dialog_message.to_owned()),
            text: None,
        }]
    }

    fn search_url(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<Url, SourceError> {
        let mut url = self.base()?;
        if !query.is_empty() {
            url.path_segments_mut()
                .map_err(|()| SourceError::Other("cannot build search path".to_owned()))?
                .push(&self.config.search_path);
            url.query_pairs_mut()
                .append_pair("s", query)
                .append_pair("page", &page.to_string());
            return Ok(url);
        }

        let genre_state = filters
            .iter()
            .find(|change| change.position == 3)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .unwrap_or(0);
        let order_state = filters
            .iter()
            .find(|change| change.position == 4)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .unwrap_or(0);

        let genre_id = self.resolve_genre_id(genre_state);
        if genre_state != 0
            && let Some(path) = genre_id.as_deref()
        {
            url.path_segments_mut()
                .map_err(|()| SourceError::Other("cannot build genre path".to_owned()))?
                .extend(path.split('/').filter(|seg| !seg.is_empty()));
        }
        if genre_id
            .as_deref()
            .is_some_and(|id| id.starts_with("genre/"))
        {
            let order_id = ORDER_BY_IDS.get(order_state).copied().unwrap_or("latest");
            url.query_pairs_mut().append_pair("m_orderby", order_id);
        }
        url.query_pairs_mut().append_pair("page", &page.to_string());
        Ok(url)
    }

    fn resolve_genre_id(&self, state: usize) -> Option<String> {
        match state {
            0 => Some(String::new()),
            1 => Some("completed".to_owned()),
            idx => self
                .cached_genres()
                .and_then(|genres| genres.get(idx - 2).map(|(_, id)| id.clone())),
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

fn sanitize_custom_url(raw: &str, default_url: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Some(default_url.to_owned());
    }
    let parsed = Url::parse(trimmed).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let host = parsed.host_str()?;
    let formatted = match parsed.port() {
        Some(port) => format!("{}://{host}:{port}", parsed.scheme()),
        None => format!("{}://{host}", parsed.scheme()),
    };
    Some(formatted)
}

#[async_trait]
impl Source for ManhwaZ {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(self.base()?.to_string()).await?;
        parse_popular(&doc, &base, &self.config.popular_manga_selector)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}/?page={page}", self.current_base_url());
        let (doc, base) = self.get_doc(url).await?;
        parse_manga_list(
            &doc,
            &base,
            &self.config.latest_updates_selector,
            self.config.latest_updates_next_page_selector.as_deref(),
        )
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = self.search_url(page, query, filters)?;
        let (doc, base) = self.get_doc(url.to_string()).await?;
        parse_manga_list(
            &doc,
            &base,
            &self.config.latest_updates_selector,
            self.config.latest_updates_next_page_selector.as_deref(),
        )
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(self.build_filters().await)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (details, mut chapters, more_url) = {
            let (doc, base) = self.get_doc(self.manga_url(&manga)).await?;
            let now_ms = (self.now)();
            let details = parse_details(
                &doc,
                &base,
                &self.config.manga_details_author_heading,
                &self.config.manga_details_status_heading,
            )?;
            let chapters = parse_chapters(&doc, &self.config.chapter_list_selector, now_ms)?;
            let more_url = if fetch_chapters && self.config.has_quirk(Quirk::AjaxReadMoreChapters) {
                parse_readmore_url(&doc, &base)?
            } else {
                None
            };
            (details, chapters, more_url)
        };
        if let Some(url) = more_url {
            let (more_doc, _) = self.get_doc(url).await?;
            let now_ms = (self.now)();
            chapters.extend(parse_chapters(
                &more_doc,
                &self.config.chapter_list_selector,
                now_ms,
            )?);
        }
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
        let manga_url = manga.map(|m| self.manga_url(m));
        let chapter_urls = chapters
            .iter()
            .map(|ch| Some(self.chapter_url(ch)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(self.chapter_url(chapter)).await?;
        parse_pages(&doc, &base, &self.config.page_list_selector)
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
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if self.config.custom_base_url
            && position == 0
            && let PrefValue::Text(raw) = value
            && let Some(updated) = sanitize_custom_url(&raw, &self.config.base_url)
            && let Ok(mut guard) = self.base_url.lock()
        {
            *guard = updated;
        }
        Ok(self.build_preferences())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_urls_match_theme_rules() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let mehentai = ManhwaZ::new(
            sites::site("mehentai").map_err(SourceError::Other)?,
            net.clone(),
            Arc::clone(&clock),
        );
        assert_eq!(
            mehentai.search_url(2, "abc", &[])?.as_str(),
            "https://mehentai.live/tim-kiem?s=abc&page=2"
        );

        let sayhentai = ManhwaZ::new(
            sites::site("sayhentai").map_err(SourceError::Other)?,
            net,
            clock,
        );
        assert_eq!(
            sayhentai.search_url(1, "love", &[])?.as_str(),
            "https://sayhentai.cx/search?s=love&page=1"
        );
        let completed = [FilterChange {
            position: 3,
            select_state: Some(1),
            ..FilterChange::default()
        }];
        assert_eq!(
            sayhentai.search_url(1, "", &completed)?.as_str(),
            "https://sayhentai.cx/completed?page=1"
        );
        Ok(())
    }

    #[test]
    fn sanitize_custom_url_strips_path_and_default_ports() {
        assert_eq!(
            sanitize_custom_url("", "https://sayhentai.cx").as_deref(),
            Some("https://sayhentai.cx")
        );
        assert_eq!(
            sanitize_custom_url("https://mirror.example.com:443/foo", "https://sayhentai.cx")
                .as_deref(),
            Some("https://mirror.example.com")
        );
        assert_eq!(
            sanitize_custom_url("http://mirror.example.com:8080/bar", "https://sayhentai.cx")
                .as_deref(),
            Some("http://mirror.example.com:8080")
        );
        assert_eq!(
            sanitize_custom_url("not a url", "https://sayhentai.cx"),
            None
        );
    }
}
