mod date;
mod html;
mod markdown;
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
    FilterGroup, parse_chapters, parse_details, parse_filter_groups, parse_manga_list, parse_pages,
};
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const FILTER_HINT: &str = "Tap 'Reset' to load filters";

pub struct KomikIndo {
    config: Site,
    info: SourceInfo,
    net: Net,
    now: Clock,
    filters: Mutex<Option<Vec<FilterGroup>>>,
}

impl KomikIndo {
    #[must_use]
    pub fn new(config: Site, net: Net, now: Clock) -> Self {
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
            now,
            filters: Mutex::new(None),
        }
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn list_url(&self, page: i32) -> Result<Url, SourceError> {
        let page_path = if page > 1 {
            format!("page/{page}/")
        } else {
            String::new()
        };
        let raw = format!(
            "{}/{}/{page_path}",
            self.config.base_url, self.config.manga_list_path
        );
        Url::parse(&raw).map_err(|error| SourceError::Other(format!("invalid list url: {error}")))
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

    async fn fetch_list(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url.to_string()).await?;
        parse_manga_list(&doc, &base)
    }

    async fn fetch_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(self.manga_url(&manga)).await?;
        let mut details = parse_details(&doc, &base)?;
        details.url.clone_from(&manga.url);
        let next_chapters = if fetch_chapters {
            parse_chapters(&doc, &base, (self.now)())?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: next_chapters,
            related: None,
        })
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.first().copied() != Some("komik") {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).copied().filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/komik/{slug}/"),
            ..SManga::default()
        };
        Ok(Some(
            self.fetch_update(manga, Vec::new(), false).await?.manga,
        ))
    }

    fn cached_filters(&self) -> Option<Vec<FilterGroup>> {
        self.filters.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_filters(&self) -> Result<Vec<FilterGroup>, SourceError> {
        if let Some(groups) = self.cached_filters() {
            return Ok(groups);
        }
        let url = format!("{}/{}/", self.config.base_url, self.config.manga_list_path);
        let (doc, _) = self.get_doc(url).await?;
        let groups = parse_filter_groups(&doc)?;
        if let Ok(mut guard) = self.filters.lock() {
            *guard = Some(groups.clone());
        }
        Ok(groups)
    }

    async fn build_filters(&self) -> Vec<Filter> {
        if self.cached_filters().is_none() {
            let _preload = self.load_filters().await;
            return vec![Filter::Header {
                name: FILTER_HINT.to_owned(),
            }];
        }
        self.cached_filters()
            .unwrap_or_default()
            .into_iter()
            .map(group_to_filter)
            .collect()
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

fn group_to_filter(group: FilterGroup) -> Filter {
    if group.param.ends_with("[]") {
        Filter::Group {
            name: group.name,
            filters: group
                .options
                .into_iter()
                .map(|(name, _)| Filter::CheckBox {
                    name,
                    default: false,
                })
                .collect(),
        }
    } else {
        Filter::Select {
            name: group.name,
            values: group.options.into_iter().map(|(name, _)| name).collect(),
            default: 0,
        }
    }
}

fn apply_filter_params(url: &mut Url, groups: &[FilterGroup], changes: &[FilterChange]) {
    let mut qp = url.query_pairs_mut();
    for (index, group) in groups.iter().enumerate() {
        let Ok(position) = i32::try_from(index) else {
            continue;
        };
        if group.param.ends_with("[]") {
            for change in changes {
                if change.position == position
                    && let Some(sub) = change.group_change.as_deref()
                    && sub.check_box_state == Some(true)
                    && let Ok(opt_idx) = usize::try_from(sub.position)
                    && let Some((_, value)) = group.options.get(opt_idx)
                {
                    qp.append_pair(&group.param, value);
                }
            }
        } else {
            let selected = changes
                .iter()
                .find(|change| change.position == position)
                .and_then(|change| change.select_state)
                .and_then(|state| usize::try_from(state).ok())
                .unwrap_or(0);
            if let Some((_, value)) = group.options.get(selected) {
                qp.append_pair(&group.param, value);
            }
        }
    }
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for KomikIndo {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = self.list_url(page)?;
        url.query_pairs_mut().append_pair("order", "popular");
        self.fetch_list(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = self.list_url(page)?;
        url.query_pairs_mut().append_pair("order", "update");
        self.fetch_list(&url).await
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
        let groups = self.load_filters().await.unwrap_or_default();
        let mut url = self.list_url(page)?;
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            url.query_pairs_mut().append_pair("title", trimmed);
        }
        apply_filter_params(&mut url, &groups, filters);
        self.fetch_list(&url).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(self.build_filters().await)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_update(manga, chapters, fetch_chapters).await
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
        let (doc, base) = self.get_doc(self.chapter_url(chapter)).await?;
        parse_pages(&doc, &base)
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
        assert!(absolute_url("https://komikindo.sh/komik/a/").is_some());
        assert!(absolute_url("http://komikindo.ch/komik/a/").is_some());
        assert!(absolute_url("ftp://komikindo.ch/komik/a/").is_none());
        assert!(absolute_url("solo leveling").is_none());
    }

    #[test]
    fn list_urls_use_site_manga_list_path() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let komikindo = KomikIndo::new(
            sites::site("komikindoid").map_err(SourceError::Other)?,
            net.clone(),
            Arc::clone(&clock),
        );
        let bacakomik = KomikIndo::new(
            sites::site("bacakomik").map_err(SourceError::Other)?,
            net,
            clock,
        );
        assert_eq!(
            komikindo.list_url(1)?.as_str(),
            "https://komikindo.sh/daftar-manga/"
        );
        assert_eq!(
            komikindo.list_url(2)?.as_str(),
            "https://komikindo.sh/daftar-manga/page/2/"
        );
        assert_eq!(
            bacakomik.list_url(1)?.as_str(),
            "https://bacakomik.cx/daftar-komik/"
        );
        assert_eq!(
            bacakomik.list_url(3)?.as_str(),
            "https://bacakomik.cx/daftar-komik/page/3/"
        );
        Ok(())
    }

    #[tokio::test]
    async fn filters_show_hint_until_loaded() -> Result<(), SourceError> {
        let net = Net::Tape("unused-tape".into());
        let clock: Clock = Arc::new(|| 0);
        let source = KomikIndo::new(sites::site("komikindoid").unwrap(), net, clock);
        let filters = source.filters().await?;
        assert!(
            matches!(filters.as_slice(), [Filter::Header { name }] if name == FILTER_HINT),
            "unexpected filters: {filters:?}"
        );
        Ok(())
    }
}
