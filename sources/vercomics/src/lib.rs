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
use crate::parse::{parse_details, parse_manga_list, parse_pages};
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const FILTER_HEADER: &str = "Los filtros serán ignorados si la búsqueda no está vacía.";
const GENRE_FILTER_NAME: &str = "Filtrar por género";

pub struct VerComics {
    config: Site,
    info: SourceInfo,
    net: Net,
    genres: Mutex<Vec<(String, String)>>,
}

impl VerComics {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: false,
            is_configurable: false,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        let genres = Mutex::new(config.genres.clone());
        Self {
            config,
            info,
            net,
            genres,
        }
    }

    fn pp_layout(&self) -> bool {
        self.config.quirks.contains(&Quirk::PpLayout)
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn popular_url(&self, page: i32) -> String {
        format!(
            "{}/{}/page/{page}",
            self.config.base_url, self.config.url_suffix
        )
    }

    fn search_query_url(&self, page: i32, query: &str) -> Result<Url, SourceError> {
        let mut url = self.base()?;
        let page = page.to_string();
        {
            let mut segments = url.path_segments_mut().map_err(|()| {
                SourceError::Other("cannot build a path for the base url".to_owned())
            })?;
            segments.clear();
            if self.config.use_suffix_on_search {
                push_path_segments(&mut segments, &self.config.url_suffix);
            }
            segments.push("page");
            segments.push(&page);
        }
        url.query_pairs_mut().append_pair("s", query);
        Ok(url)
    }

    fn genre_search_url(&self, page: i32, uri_part: &str) -> Result<Url, SourceError> {
        let mut url = self.base()?;
        if uri_part.is_empty() {
            return Ok(url);
        }
        let page = page.to_string();
        {
            let mut segments = url.path_segments_mut().map_err(|()| {
                SourceError::Other("cannot build a path for the base url".to_owned())
            })?;
            segments.clear();
            push_path_segments(&mut segments, &self.config.genre_suffix);
            push_path_segments(&mut segments, uri_part);
            segments.push("page");
            segments.push(&page);
        }
        Ok(url)
    }

    fn selected_genre_uri(&self, filters: &[FilterChange]) -> String {
        let Some(state) = filters
            .iter()
            .find(|change| change.position == 2)
            .and_then(|change| change.select_state)
        else {
            return String::new();
        };
        let Ok(index) = usize::try_from(state) else {
            return String::new();
        };
        self.genres
            .lock()
            .ok()
            .and_then(|genres| genres.get(index).map(|(_, slug)| slug.clone()))
            .unwrap_or_default()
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

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn push_path_segments(segments: &mut url::PathSegmentsMut<'_>, raw: &str) {
    if raw.is_empty() {
        segments.push("");
        return;
    }
    for part in raw.split(['/', '\\']) {
        segments.push(part);
    }
}

#[async_trait]
impl Source for VerComics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(self.popular_url(page)).await?;
        parse_manga_list(&doc, &base, self.pp_layout())
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = if query.is_empty() {
            let uri_part = self.selected_genre_uri(filters);
            self.genre_search_url(page, &uri_part)?
        } else {
            self.search_query_url(page, query)?
        };
        let (doc, base) = self.get_doc(url.to_string()).await?;
        parse_manga_list(&doc, &base, self.pp_layout())
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let values = self
            .genres
            .lock()
            .ok()
            .map_or_default(|genres| genres.iter().map(|(name, _)| name.clone()).collect());
        Ok(vec![
            Filter::Header {
                name: FILTER_HEADER.to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: GENRE_FILTER_NAME.to_owned(),
                values,
                default: 0,
            },
        ])
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let chapter = SChapter {
            name: manga.title.clone().unwrap_or_default(),
            url: manga.url.clone(),
            ..SChapter::default()
        };
        let mut updated_manga = if fetch_details {
            let (doc, _) = self.get_doc(self.manga_url(&manga)).await?;
            let (details, discovered) = parse_details(
                &doc,
                &manga.url,
                &self.config.base_url,
                &self.config.genre_suffix,
                self.pp_layout(),
            )?;
            if let Ok(mut genres) = self.genres.lock() {
                for pair in discovered {
                    if !genres.contains(&pair) {
                        genres.push(pair);
                    }
                }
            }
            details
        } else {
            manga
        };
        updated_manga.initialized = true;
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: vec![chapter],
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
        let (doc, base) = self.get_doc(self.chapter_url(chapter)).await?;
        parse_pages(&doc, &base, self.pp_layout())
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
    fn urls_match_site_configuration() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let vcp = VerComics::new(
            sites::site("vcpvmp").map_err(SourceError::Other)?,
            net.clone(),
            Arc::clone(&clock),
        );
        let chochox = VerComics::new(
            sites::site("chochox").map_err(SourceError::Other)?,
            net,
            clock,
        );

        assert_eq!(
            vcp.popular_url(1),
            "https://vercomicsporno.com/sex-comixxx/page/1"
        );
        assert_eq!(
            vcp.search_query_url(2, "love")?.as_str(),
            "https://vercomicsporno.com/sex-comixxx/page/2?s=love"
        );
        assert_eq!(
            vcp.genre_search_url(1, "anal")?.as_str(),
            "https://vercomicsporno.com/tags/anal/page/1"
        );
        assert_eq!(
            vcp.genre_search_url(1, "")?.as_str(),
            "https://vercomicsporno.com/"
        );

        assert_eq!(chochox.popular_url(1), "https://chochox.com/porno/page/1");
        assert_eq!(
            chochox.search_query_url(1, "naruto")?.as_str(),
            "https://chochox.com/page/1?s=naruto"
        );
        assert_eq!(
            chochox.genre_search_url(2, "full-color")?.as_str(),
            "https://chochox.com/tag/full-color/page/2"
        );
        Ok(())
    }
}
