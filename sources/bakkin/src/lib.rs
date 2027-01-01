mod model;
mod preferences;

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
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::model::{Series, parse_series_map};
use crate::preferences::{Settings, http_url};
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct BakkinReaderX {
    info: SourceInfo,
    settings: Settings,
    net: Net,
    series_cache: Mutex<Vec<Series>>,
}

impl BakkinReaderX {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let settings = Settings::new(&config);
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: false,
            is_configurable: true,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url),
        };
        Self {
            info,
            settings,
            net,
            series_cache: Mutex::new(Vec::new()),
        }
    }

    fn main_url(&self) -> String {
        format!(
            "{}main.php{}",
            self.settings.base_url(),
            self.settings.quality()
        )
    }

    async fn fetch_all_series(&self) -> Result<Vec<Series>, SourceError> {
        if let Ok(guard) = self.series_cache.lock()
            && !guard.is_empty()
        {
            return Ok(guard.clone());
        }
        let response = self
            .net
            .send(Request::get(self.main_url()))
            .await?
            .success()?;
        let series = parse_series_map(&response.text())?;
        if let Ok(mut guard) = self.series_cache.lock() {
            guard.clone_from(&series);
        }
        Ok(series)
    }

    async fn fetch_series(&self, dir: &str) -> Result<Series, SourceError> {
        self.fetch_all_series()
            .await?
            .into_iter()
            .find(|series| series.dir == dir)
            .ok_or_else(|| SourceError::Other(format!("series not found: {dir}")))
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base_url = self.settings.base_url();
        let base = Url::parse(&base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let Some(series_dir) = url
            .fragment()
            .and_then(|fragment| fragment.split('&').find_map(|part| part.strip_prefix("m=")))
        else {
            return Ok(None);
        };
        let series = self.fetch_all_series().await?;
        Ok(series
            .into_iter()
            .find(|entry| entry.dir == series_dir)
            .map(|entry| entry.to_s_manga(&base_url, false)))
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}#m={}", self.settings.base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> Result<String, SourceError> {
        let mut parts = chapter.url.split('/');
        let (Some(m), Some(v), Some(c)) = (parts.next(), parts.next(), parts.next()) else {
            return Err(SourceError::Other(format!(
                "invalid chapter url: {}",
                chapter.url
            )));
        };
        Ok(format!("{}#m={m}&v={v}&c={c}", self.settings.base_url()))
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

#[async_trait]
impl Source for BakkinReaderX {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search(page, "", &[]).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Other(
            "latest updates not supported".to_owned(),
        ))
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = http_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        let base_url = self.settings.base_url();
        let needle = query.to_lowercase();
        let blank = query.trim().is_empty();
        let mangas = self
            .fetch_all_series()
            .await?
            .into_iter()
            .filter(|series| blank || series.display_name().to_lowercase().contains(&needle))
            .map(|series| series.to_s_manga(&base_url, false))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let series = self.fetch_series(&manga.url).await?;
        let base_url = self.settings.base_url();
        let chapters = series.chapters();
        Ok(MangaUpdate {
            manga: series.to_s_manga(&base_url, true),
            chapters,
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
            .map(|chapter| self.chapter_url(chapter).map(Some))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let series_dir = chapter.url.split('/').next().unwrap_or(&chapter.url);
        let series = self.fetch_series(series_dir).await?;
        let pages = series
            .find_pages(&chapter.url)
            .ok_or_else(|| SourceError::Other(format!("chapter not found: {}", chapter.url)))?;
        let base_url = self.settings.base_url();
        Ok(pages
            .iter()
            .enumerate()
            .map(|(index, path)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{base_url}{path}")),
                music_key: None,
            })
            .collect())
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

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.settings.preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.settings.set(position, value);
        Ok(self.settings.preferences())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manga_and_chapter_urls_format_fragment_links() -> Result<(), SourceError> {
        let source = BakkinReaderX::new(
            sites::site("bakkin").map_err(SourceError::Other)?,
            Net::Tape("unused".into()),
            Arc::new(|| 0),
        );
        let manga = SManga {
            url: "1_YRYR".to_owned(),
            ..SManga::default()
        };
        let chapter = SChapter {
            url: "1_YRYR/v21/c173".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            source.manga_url(&manga),
            "https://bakkin.moe/reader/#m=1_YRYR"
        );
        assert_eq!(
            source.chapter_url(&chapter)?,
            "https://bakkin.moe/reader/#m=1_YRYR&v=v21&c=c173"
        );
        Ok(())
    }

    #[tokio::test]
    async fn deeplink_search_resolves_series_from_fragment() -> Result<(), SourceError> {
        let tape =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/bakkin/en/tape");
        let source = BakkinReaderX::new(
            sites::site("bakkin").unwrap(),
            Net::Tape(tape),
            Arc::new(|| 0),
        );
        let found = source
            .search(1, "https://bakkin.moe/reader/#m=1_YRYR&v=v21&c=c173", &[])
            .await?;
        assert_eq!(found.mangas.len(), 1);
        assert_eq!(
            found
                .mangas
                .first()
                .expect("expected test fixture entry")
                .url,
            "1_YRYR"
        );
        assert_eq!(
            found
                .mangas
                .first()
                .expect("expected test fixture entry")
                .title
                .as_deref(),
            Some("Yuru Yuri")
        );

        let wrong_host = source
            .search(1, "https://example.com/reader/#m=1_YRYR", &[])
            .await?;
        assert_eq!(wrong_host.mangas, Vec::new());
        Ok(())
    }
}
