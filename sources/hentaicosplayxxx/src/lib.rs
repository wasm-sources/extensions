mod date;
mod html;
mod parse;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::parse_date;
use crate::html::doc_base_url;
use crate::parse::{
    apply_manga_details, parse_listing, parse_manga_by_url, parse_pages, parse_tags,
};
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const SEARCH_HINT: &str = "Ignored with text search";

static DATE_CACHE: LazyLock<Mutex<HashMap<(i64, String), String>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub struct HentaiCosplayXxx {
    config: Site,
    info: SourceInfo,
    net: Net,
    tags: Mutex<Option<Vec<(String, String)>>>,
}

impl HentaiCosplayXxx {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: false,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self {
            config,
            info,
            net,
            tags: Mutex::new(None),
        }
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.config.base_url, manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.config.base_url, chapter.url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_listing(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let listing = parse_listing(&doc, &base)?;
        if let Ok(mut cache) = DATE_CACHE.lock() {
            for (manga_url, date) in listing.dates {
                cache.insert((self.config.id, manga_url), date);
            }
        }
        Ok(listing.page)
    }

    async fn load_tags(&self) -> Result<Vec<(String, String)>, SourceError> {
        if let Ok(guard) = self.tags.lock()
            && let Some(tags) = guard.as_ref()
        {
            return Ok(tags.clone());
        }
        let url = format!("{}/ranking-tag/", self.config.base_url);
        let (doc, _) = self.get_doc(url).await?;
        let tags = parse_tags(&doc)?;
        if let Ok(mut guard) = self.tags.lock() {
            *guard = Some(tags.clone());
        }
        Ok(tags)
    }

    fn cached_tags(&self) -> Option<Vec<(String, String)>> {
        self.tags.lock().ok().and_then(|guard| guard.clone())
    }

    async fn selected_tag(&self, filters: &[FilterChange]) -> Result<String, SourceError> {
        let Some(state) = filters
            .iter()
            .find(|change| change.position == 2)
            .and_then(|change| change.select_state)
        else {
            return Ok(String::new());
        };
        let state = usize::try_from(state).unwrap_or(0);
        let tags = self.load_tags().await?;
        Ok(tags
            .get(state)
            .map_or_else(String::new, |(_, href)| href.clone()))
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if !matches!(segments.first().copied(), Some("image" | "story")) {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).copied().filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let (doc, _) = self
            .get_doc(format!("{}/image/{slug}/", self.config.base_url))
            .await?;
        Ok(Some(parse_manga_by_url(&doc, slug)?))
    }

    fn cached_date(&self, manga_url: &str) -> Option<String> {
        DATE_CACHE
            .lock()
            .ok()
            .and_then(|cache| cache.get(&(self.config.id, manga_url.to_owned())).cloned())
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

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for HentaiCosplayXxx {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_listing(format!("{}/ranking/page/{page}/", self.config.base_url))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_listing(format!("{}/search/page/{page}/", self.config.base_url))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        let url = if query.is_empty() {
            let tag = self.selected_tag(filters).await?;
            if tag.is_empty() {
                format!("{}/search/page/{page}/", self.config.base_url)
            } else {
                format!("{}{tag}page/{page}/", self.config.base_url)
            }
        } else {
            let keyword = query.trim().replace(' ', "+");
            format!(
                "{}/search/keyword/{keyword}/page/{page}/",
                self.config.base_url
            )
        };
        self.fetch_listing(url).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if self.cached_tags().is_none() {
            let _preload = self.load_tags().await;
            return Ok(vec![Filter::Header {
                name: FILTER_HINT.to_owned(),
            }]);
        }
        let values = self
            .cached_tags()
            .unwrap_or_default()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        Ok(vec![
            Filter::Header {
                name: SEARCH_HINT.to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Ranked Tags".to_owned(),
                values,
                default: 0,
            },
        ])
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if fetch_details {
            let (doc, _) = self.get_doc(self.manga_url(&manga)).await?;
            apply_manga_details(&doc, &mut manga)?;
        }
        manga.initialized = true;
        let updated_chapters = if fetch_chapters {
            let date = self.cached_date(&manga.url);
            vec![SChapter {
                url: manga.url.replace("/image/", "/story/"),
                name: "Gallery".to_owned(),
                date_upload: parse_date(date.as_deref()),
                ..SChapter::default()
            }]
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga,
            chapters: updated_chapters,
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
        let (doc, _) = self.get_doc(self.chapter_url(chapter)).await?;
        parse_pages(&doc)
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
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_url_accepts_http_and_https_only() {
        assert!(absolute_url("https://hentai-cosplay-xxx.com/image/a/").is_some());
        assert!(absolute_url("http://hentai-img.com/story/a/").is_some());
        assert!(absolute_url("ftp://hentai-img.com/image/a/").is_none());
        assert!(absolute_url("love").is_none());
        assert!(absolute_url("").is_none());
    }

    #[tokio::test]
    async fn filters_show_hint_before_loading() -> Result<(), SourceError> {
        let source = HentaiCosplayXxx::new(
            sites::site("hentaicosplay").unwrap(),
            Net::Tape("unused-tape".into()),
            Arc::new(|| 0),
        );
        let filters = source.filters().await?;
        assert!(matches!(
            filters.as_slice(),
            [Filter::Header { name }] if name == FILTER_HINT
        ));
        Ok(())
    }
}
