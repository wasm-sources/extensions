mod html;
mod parse;
pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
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
use crate::parse::{parse_chapters, parse_details, parse_pages};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct MangaCatalog {
    info: SourceInfo,
    source_list: Vec<SManga>,
    quirks: Vec<Quirk>,
    net: Net,
    updating: Mutex<HashSet<String>>,
}

impl MangaCatalog {
    #[must_use]
    pub fn new(site: Site, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: site.id,
            display_name: format!("{} ({})", site.name, site.lang.to_uppercase()),
            name: site.name.clone(),
            lang: site.lang.clone(),
            supports_latest: false,
            is_configurable: false,
            base_url: Some(site.base_url.clone()),
            home_url: Some(site.base_url.clone()),
        };
        Self {
            info,
            source_list: catalog(&site),
            quirks: site.quirks,
            net,
            updating: Mutex::new(HashSet::new()),
        }
    }

    fn manga_slug(&self, raw: &str) -> String {
        if self.quirks.contains(&Quirk::TowerOfGodLayout) {
            return "tower-of-god".to_owned();
        }
        let slug = extract_slug(raw);
        if self.quirks.contains(&Quirk::SoloLevelingSeriesUrls) && slug == "solo-leveling-novel" {
            return "solo-leveling-light-novel".to_owned();
        }
        slug
    }

    fn manga_url(&self, manga: &SManga) -> String {
        let base_url = self.info.base_url.as_deref().unwrap_or_default();
        if self.quirks.contains(&Quirk::TowerOfGodLayout) {
            return base_url.to_owned();
        }
        let slug = self.manga_slug(&manga.url);
        if self.quirks.contains(&Quirk::SoloLevelingSeriesUrls)
            && let Some(series_id) = solo_leveling_series_id(&slug)
        {
            return format!("{base_url}/series/{series_id}/{slug}");
        }
        format!("{base_url}/manga/{slug}/")
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        let base_url = self.info.base_url.as_deref().unwrap_or_default();
        format!("{base_url}{}", chapter_path(&chapter.url))
    }

    fn manga_by_url(&self, url: &Url) -> Option<SManga> {
        let base = self.info.base_url.as_deref().and_then(http_url)?;
        if url.host_str() != base.host_str() {
            return None;
        }

        let slug = self.manga_slug(url.path());
        self.source_list
            .iter()
            .find(|manga| manga.url == slug)
            .cloned()
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let request = self.request(
            url,
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        );
        let response = self.net.send(request).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        let request = self.request(
            url,
            "image/avif,image/webp,image/png,image/svg+xml,image/*;q=0.8,*/*;q=0.5",
        );
        Ok(self.net.send(request).await?.success()?.into_fetched())
    }

    fn request(&self, url: &str, accept: &str) -> Request {
        let base_url = self.info.base_url.as_deref().unwrap_or_default();
        Request::get(url)
            .header("Accept", accept)
            .header("Referer", format!("{base_url}/"))
    }
}

struct UpdateGuard<'a> {
    updating: &'a Mutex<HashSet<String>>,
    url: &'a str,
}

impl<'a> UpdateGuard<'a> {
    fn start(updating: &'a Mutex<HashSet<String>>, url: &'a str) -> Result<Self, SourceError> {
        let mut urls = updating
            .lock()
            .map_err(|error| SourceError::Other(error.to_string()))?;
        if !urls.insert(url.to_owned()) {
            return Err(SourceError::Other(
                "manga update already in progress".to_owned(),
            ));
        }
        drop(urls);
        Ok(Self { updating, url })
    }
}

impl Drop for UpdateGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut urls) = self.updating.lock() {
            urls.remove(self.url);
        }
    }
}

fn extract_slug(raw: &str) -> String {
    let trimmed = raw.trim_end_matches('/');
    trimmed.rsplit('/').next().unwrap_or(trimmed).to_owned()
}

fn solo_leveling_series_id(slug: &str) -> Option<&'static str> {
    match slug {
        "solo-leveling" => Some("SLorg72dcac4836cc453fb76"),
        "solo-leveling-light-novel" => Some("zKg8ulFDA2yxKstH3RGsWEOb"),
        "solo-leveling-ragnarok" => Some("SLorg4bc753da1b92d602b39"),
        "solo-leveling-ragnarok-novel" => Some("OnSYBIWKqQkHjInP8nUAwuy6"),
        _ => None,
    }
}

fn chapter_path(raw: &str) -> String {
    if raw.starts_with("http")
        && let Ok(parsed) = Url::parse(raw)
    {
        return parsed.path().to_owned();
    }
    raw.to_owned()
}

fn catalog(site: &Site) -> Vec<SManga> {
    let Some(entries) = &site.source_list else {
        let slug = if site.quirks.contains(&Quirk::TowerOfGodLayout) {
            "tower-of-god".to_owned()
        } else {
            extract_slug(&site.base_url)
        };
        return vec![manga_entry(site.name.clone(), slug)];
    };
    let mut mangas: Vec<_> = entries
        .iter()
        .map(|entry| manga_entry(entry.title.clone(), extract_slug(&entry.path)))
        .collect();

    if site.quirks.contains(&Quirk::OnePunchManLayout) {
        mangas.sort_by(|left, right| left.title.cmp(&right.title));
        let mut urls = HashSet::new();
        mangas.retain(|manga| urls.insert(manga.url.clone()));
    }
    mangas
}

fn manga_entry(title: String, url: String) -> SManga {
    SManga {
        title: Some(title),
        url,
        ..SManga::default()
    }
}

fn manga_page(mangas: Vec<SManga>) -> MangasPage {
    MangasPage {
        mangas,
        has_next_page: false,
    }
}

fn http_url(raw: &str) -> Option<Url> {
    Url::parse(raw.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

fn slug_matches(manga: &SManga, query: &str) -> bool {
    manga.url.to_lowercase().contains(query)
}

#[async_trait]
impl Source for MangaCatalog {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(manga_page(self.source_list.clone()))
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = http_url(query) {
            return Ok(manga_page(self.manga_by_url(&url).into_iter().collect()));
        }

        let title_query = query.to_lowercase();
        let slug_query = query.trim().replace(' ', "-").to_lowercase();
        let mangas = self.source_list.iter().filter(|manga| {
            manga
                .title
                .as_ref()
                .is_some_and(|title| title.to_lowercase().contains(&title_query))
                || slug_matches(manga, &slug_query)
        });
        Ok(manga_page(mangas.cloned().collect()))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(SourceError::Other(
                "manga update requested without details or chapters".to_owned(),
            ));
        }
        let _update = UpdateGuard::start(&self.updating, &manga.url)?;
        let target_url = self.manga_url(&manga);
        let (doc, base) = self.get_doc(&target_url).await?;
        let mut details = parse_details(&doc, &base, &self.quirks)?;
        details.initialized = true;
        let chapters = parse_chapters(&doc, &base, &self.quirks)?;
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
        Ok((
            manga.map(|manga| self.manga_url(manga)),
            chapters
                .iter()
                .map(|chapter| Some(self.chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let target_url = self.chapter_url(chapter);
        let (doc, base) = self.get_doc(&target_url).await?;
        parse_pages(&doc, &base, &self.quirks)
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
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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

    #[tokio::test]
    async fn catalog_search_matches_slugs_and_same_host_urls() {
        let site = sites::site("readchainsawmanmangaonline").unwrap();
        let base = site.base_url.clone();
        let source = MangaCatalog::new(site, Net::Tape("unused".into()), Arc::new(|| 0));
        let matches = source.search(1, "  YoGeN No NaYuTa  ", &[]).await.unwrap();
        assert_eq!(
            matches.mangas.first().unwrap().title.as_deref(),
            Some("Nayuta")
        );
        assert!(!matches.has_next_page);

        let url = format!("{base}/manga/chainsaw-man-colored?from=search#top");
        let matches = source.search(1, &url, &[]).await.unwrap();
        assert_eq!(matches.mangas.len(), 1);
        assert_eq!(
            matches.mangas.first().unwrap().title.as_deref(),
            Some("Colored")
        );
        let duplicate_entries = source.search(1, "chainsaw man colored", &[]).await.unwrap();
        assert_eq!(duplicate_entries.mangas.len(), 2);

        let url = "https://example.com/manga/chainsaw-man-colored/";
        assert_eq!(source.search(1, url, &[]).await.unwrap().mangas, Vec::new());
    }

    #[test]
    fn one_punch_man_sorts_its_catalog() {
        let site = sites::site("readonepunchmanmangaonlinetwo").unwrap();
        let mangas = catalog(&site);
        let titles: Vec<_> = mangas
            .iter()
            .filter_map(|manga| manga.title.as_deref())
            .collect();
        assert_eq!(titles.first(), Some(&"Bug Ego"));
        assert!(titles.is_sorted());
    }
}
