use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ReaderDto, ResultDto, ResultsDto};
use crate::sites::{MangaUrl, Site};

mod dto;
mod parse;
pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

const API_PATH: &str = "/api";

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct PizzaReader {
    info: SourceInfo,
    site: Site,
    net: Net,
}

impl PizzaReader {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let display_name = format!("{} ({})", config.name, config.lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: config.id,
                name: config.name.clone(),
                lang: config.lang.clone(),
                supports_latest: true,
                is_configurable: false,
                display_name,
                base_url: Some(config.base_url.clone()),
                home_url: Some(config.base_url.clone()),
            },
            site: config,
            net,
        }
    }

    fn api_url(&self) -> String {
        format!("{}{API_PATH}", self.site.base_url)
    }

    fn manga_fetch_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.api_url(), manga.url)
    }

    fn chapter_fetch_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.api_url(), chapter.url)
    }

    fn search_url(&self, query: &str) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{}/search/", self.api_url()))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid search url".to_owned()))?
            .pop_if_empty()
            .push(query);
        Ok(url.to_string())
    }

    fn normalize_url(&self, url: &str) -> String {
        if self.site.force_https
            && let Ok(mut parsed) = Url::parse(url)
            && parsed.scheme() == "http"
            && parsed.set_scheme("https").is_ok()
        {
            return parsed.into();
        }
        url.to_owned()
    }

    async fn read<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let url = self.normalize_url(&url);
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn comics(&self) -> Result<ResultsDto, SourceError> {
        self.read(format!("{}/comics", self.api_url())).await
    }

    fn manga_web_url(&self, manga: &SManga) -> String {
        match self.site.manga_url {
            MangaUrl::Path => format!("{}{}", self.site.base_url, manga.url),
            MangaUrl::MangaSegment => format!(
                "{}/manga/{}",
                self.site.base_url,
                manga.url.rsplit('/').next().unwrap_or_default()
            ),
        }
    }

    fn chapter_web_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.site.base_url, chapter.url)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        let url = self.normalize_url(url);
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[async_trait]
impl Source for PizzaReader {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let result = self.comics().await?;
        Ok(MangasPage {
            mangas: result.comics.iter().map(parse::popular_manga).collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let result = self.comics().await?;
        let mangas = parse::latest_mangas(&result.comics);
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if Url::parse(query).is_ok_and(|url| matches!(url.scheme(), "http" | "https")) {
            return Err(SourceError::Other(
                "getMangaByUrl not implemented".to_owned(),
            ));
        }
        let result = self.read::<ResultsDto>(self.search_url(query)?).await?;
        Ok(MangasPage {
            mangas: result.comics.iter().map(parse::popular_manga).collect(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        details: bool,
        chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !details && !chapters_requested {
            return Err(SourceError::Other(
                "getMangaUpdate called with nothing to fetch".to_owned(),
            ));
        }
        let result = self.read::<ResultDto>(self.manga_fetch_url(&manga)).await?;
        let comic = result
            .comic
            .as_ref()
            .ok_or_else(|| SourceError::Other("comic is null".to_owned()))?;
        let updated = parse::manga_details(comic);
        let chapters = comic
            .chapters
            .iter()
            .map(parse::chapter)
            .collect::<Result<Vec<_>, _>>()?;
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
        let manga_url = manga.map(|manga| self.manga_web_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_web_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let result = self
            .read::<ReaderDto>(self.chapter_fetch_url(chapter))
            .await?;
        let chapter = result
            .chapter
            .as_ref()
            .ok_or_else(|| SourceError::Other("chapter is null".to_owned()))?;
        Ok(chapter
            .pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page.clone()),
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
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sites::source_id;

    #[test]
    fn force_https_upgrades_http_urls_only_when_enabled() {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let ddt = PizzaReader::new(
            sites::site("ddtteam").unwrap(),
            net.clone(),
            Arc::clone(&clock),
        );
        let fmteam = PizzaReader::new(sites::site("fmteam").unwrap(), net, clock);
        assert_eq!(
            ddt.normalize_url("http://ddt.hastateam.com/api/comics"),
            "https://ddt.hastateam.com/api/comics"
        );
        assert_eq!(
            ddt.normalize_url("https://ddt.hastateam.com/api/comics"),
            "https://ddt.hastateam.com/api/comics"
        );
        assert_eq!(
            fmteam.normalize_url("http://fmteam.fr/api/comics"),
            "http://fmteam.fr/api/comics"
        );
    }

    #[test]
    fn source_ids_match_the_recorded_sites() {
        assert_eq!(source_id("FMTEAM", "fr", 2), 7_699_632_518_084_274_667);
        assert_eq!(
            source_id("Phoenix Scans", "it", 2),
            6_272_882_172_599_295_519
        );
        assert_eq!(source_id("fmteam", "fr", 2), 7_699_632_518_084_274_667);
        assert_eq!(source_id("Blue Solo", "fr", 1), 2_095_949_455_655_924_623);
        assert_eq!(
            source_id("GTO The Great Site", "it", 2),
            2_773_063_800_266_255_222
        );
        assert_eq!(
            source_id("HNI-Scantrad", "all", 1),
            4_972_198_006_998_831_006
        );
        assert_eq!(source_id("LupiTeam", "it", 2), 148_102_640_598_931_038);
        assert_eq!(
            source_id("TuttoAnimeManga", "it", 1),
            2_102_507_871_480_604_746
        );
        assert_eq!(
            source_id("Manga-Corporation", "fr", 1),
            1_528_177_119_657_303_302
        );
    }
}
