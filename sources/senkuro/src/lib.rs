mod dto;
mod filters;
mod queries;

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
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    TachiyomiChapterPagesResponseDto, TachiyomiChaptersResponseDto, TachiyomiMangaInfoResponseDto,
    TachiyomiSearchFiltersResponseDto, TachiyomiSearchResponseDto,
};
use crate::filters::{
    LabelFilter, apply_filters, build_filter_list, labels_from_dto, mirror_title,
};
use crate::queries::{
    CHAPTERS_QUERY, DETAILS_QUERY, EmptyObject, FILTERS_QUERY, FetchTachiyomiChapterPagesVariables,
    FetchTachiyomiChaptersVariables, FetchTachiyomiMangaVariables, OrderByDto, PAGES_QUERY,
    SEARCH_QUERY, SearchTachiyomiMangaVariables, graphql_body, parse_graphql,
};
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const OFFSET_COUNT: i32 = 10;
const USER_AGENT: &str = "Tachiyomi (+https://github.com/keiyoushi/extensions-source)";
const APP_VERSION: &str = "060626";
const APP_ID_SENKURO: &str = "4026531840100";
const APP_ID_SENKOGNITO: &str = "5033164800100";
const PREF_MIRROR: &str = "preferred_mirror";

pub struct Senkuro {
    config: Site,
    info: SourceInfo,
    net: Net,
    mirror_index: Mutex<usize>,
    labels: Mutex<Option<Vec<LabelFilter>>>,
}

impl Senkuro {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let is_configurable = config.mirrors.len() > 1;
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: false,
            is_configurable,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self {
            config,
            info,
            net,
            mirror_index: Mutex::new(0),
            labels: Mutex::new(None),
        }
    }

    fn base_url(&self) -> String {
        if self.config.mirrors.len() > 1
            && let Ok(guard) = self.mirror_index.lock()
            && let Some(mirror) = self.config.mirrors.get(*guard)
        {
            return mirror.url.clone();
        }
        self.config.base_url.clone()
    }

    fn api_url(&self) -> String {
        format!(
            "{}/graphql",
            self.base_url().replace("https://", "https://api.")
        )
    }

    fn app_id(&self) -> &'static str {
        if self.config.name == "Senkuro" {
            APP_ID_SENKURO
        } else {
            APP_ID_SENKOGNITO
        }
    }

    fn with_base_headers(&self, request: Request) -> Request {
        request
            .header("User-Agent", USER_AGENT)
            .header("Referer", format!("{}/", self.base_url()))
            .header("App-Id", self.app_id())
            .header("App-Version", APP_VERSION)
    }

    async fn graphql<T: DeserializeOwned>(&self, body: Vec<u8>) -> Result<T, SourceError> {
        let request = self
            .with_base_headers(Request::post(self.api_url(), body))
            .header("Content-Type", "application/json");
        let response = self.net.send(request).await?.success()?;
        parse_graphql(&response.text())
    }

    async fn search_page(
        &self,
        variables: SearchTachiyomiMangaVariables,
    ) -> Result<MangasPage, SourceError> {
        let body = graphql_body("searchTachiyomiManga", SEARCH_QUERY, variables)?;
        let data: TachiyomiSearchResponseDto = self.graphql(body).await?;
        let mangas: Vec<SManga> = data
            .manga_tachiyomi_search
            .mangas
            .into_iter()
            .map(dto::TachiyomiSearchMangaDto::into_smanga)
            .collect();
        let has_next_page = i32::try_from(mangas.len()).unwrap_or(i32::MAX) >= OFFSET_COUNT;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn fetch_manga_details(&self, manga_id: &str) -> Result<SManga, SourceError> {
        let body = graphql_body(
            "fetchTachiyomiManga",
            DETAILS_QUERY,
            FetchTachiyomiMangaVariables { manga_id },
        )?;
        let data: TachiyomiMangaInfoResponseDto = self.graphql(body).await?;
        data.manga_tachiyomi_info
            .map(dto::TachiyomiMangaDto::into_smanga)
            .ok_or_else(|| SourceError::Other("Manga not found".to_owned()))
    }

    async fn fetch_chapter_list(
        &self,
        manga_url: &str,
        manga_id: &str,
    ) -> Result<Vec<SChapter>, SourceError> {
        let body = graphql_body(
            "fetchTachiyomiChapters",
            CHAPTERS_QUERY,
            FetchTachiyomiChaptersVariables { manga_id },
        )?;
        let data: TachiyomiChaptersResponseDto = self.graphql(body).await?;
        Ok(data.manga_tachiyomi_chapters.into_chapters(manga_url))
    }

    fn cached_labels(&self) -> Option<Vec<LabelFilter>> {
        self.labels.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_labels(&self) -> Result<Vec<LabelFilter>, SourceError> {
        let body = graphql_body("fetchTachiyomiSearchFilters", FILTERS_QUERY, EmptyObject {})?;
        let data: TachiyomiSearchFiltersResponseDto = self.graphql(body).await?;
        let labels = labels_from_dto(data.manga_tachiyomi_search_filters.labels);
        if let Ok(mut guard) = self.labels.lock() {
            *guard = Some(labels.clone());
        }
        Ok(labels)
    }

    fn manga_url(&self, manga: &SManga) -> String {
        let Some(slug) = manga.url.split(",,").nth(1) else {
            return String::new();
        };
        format!("{}/manga/{slug}", self.base_url())
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        let parts: Vec<&str> = chapter.url.split(",,").collect();
        let (Some(manga_slug), Some(chapter_slug)) = (parts.get(1), parts.get(3)) else {
            return String::new();
        };
        format!(
            "{}/manga/{manga_slug}/chapters/{chapter_slug}",
            self.base_url()
        )
    }

    fn current_preferences(&self) -> Vec<Preference> {
        if self.config.mirrors.len() <= 1 {
            return Vec::new();
        }
        let current = self.mirror_index.lock().map_or(0, |guard| *guard);
        let entries = self
            .config
            .mirrors
            .iter()
            .map(|mirror| {
                if mirror.name.is_empty() {
                    mirror.url.clone()
                } else {
                    mirror.name.clone()
                }
            })
            .collect();
        let entry_values = (0..self.config.mirrors.len())
            .map(|index| index.to_string())
            .collect();
        vec![Preference::ListPreference {
            key: Some(PREF_MIRROR.to_owned()),
            title: Some(mirror_title(&self.config.lang).to_owned()),
            summary: Some("%s".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(current.to_string()),
            default: Some("0".to_owned()),
            entries,
            entry_values,
        }]
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        let request = self.with_base_headers(Request::get(url));
        Ok(self.net.send(request).await?.success()?.into_fetched())
    }
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

#[async_trait]
impl Source for Senkuro {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let offset = (page - 1) * OFFSET_COUNT;
        self.search_page(SearchTachiyomiMangaVariables {
            order_by: Some(OrderByDto {
                direction: "DESC",
                field: "POPULARITY_SCORE",
            }),
            offset: Some(offset),
            ..SearchTachiyomiMangaVariables::default()
        })
        .await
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
        if absolute_url(query).is_some() {
            return Err(SourceError::Other(
                "getMangaByUrl not implemented".to_owned(),
            ));
        }
        let offset = (page - 1) * OFFSET_COUNT;
        let cached = self.cached_labels();
        let variables = apply_filters(filters, cached.as_deref(), query, offset);
        self.search_page(variables).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(labels) = self.cached_labels() {
            return Ok(build_filter_list(&self.config.lang, Some(&labels)));
        }
        let _preload = self.load_labels().await;
        Ok(build_filter_list(&self.config.lang, None))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_id = manga.url.split(",,").next().unwrap_or("").to_owned();
        let manga_url = manga.url.clone();
        let mut updated_manga = if fetch_details {
            self.fetch_manga_details(&manga_id).await?
        } else {
            manga
        };
        updated_manga.initialized = true;
        let updated_chapters = if fetch_chapters {
            self.fetch_chapter_list(&manga_url, &manga_id).await?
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
        let manga_url = manga.map(|item| self.manga_url(item));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let parts: Vec<&str> = chapter.url.split(",,").collect();
        let manga_id = parts.first().copied().unwrap_or("");
        let chapter_id = parts.get(2).copied().unwrap_or("");
        let body = graphql_body(
            "fetchTachiyomiChapterPages",
            PAGES_QUERY,
            FetchTachiyomiChapterPagesVariables {
                manga_id,
                chapter_id,
            },
        )?;
        let data: TachiyomiChapterPagesResponseDto = self.graphql(body).await?;
        Ok(data
            .manga_tachiyomi_chapter_pages
            .pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(0),
                url: String::new(),
                image_url: Some(page.url),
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
        Ok(self.current_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && self.config.mirrors.len() > 1
            && let PrefValue::Text(selected) = value
            && let Ok(mut guard) = self.mirror_index.lock()
        {
            *guard = selected
                .parse::<usize>()
                .unwrap_or(0)
                .min(self.config.mirrors.len() - 1);
        }
        Ok(self.current_preferences())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_url_and_web_urls_follow_selected_mirror() {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let source = Senkuro::new(sites::site("senkuro").unwrap(), net, clock);
        assert_eq!(source.api_url(), "https://api.senkuro.me/graphql");
        assert_eq!(source.app_id(), APP_ID_SENKURO);

        let manga = SManga {
            url: "id1,,my-manga".to_owned(),
            ..SManga::default()
        };
        assert_eq!(
            source.manga_url(&manga),
            "https://senkuro.me/manga/my-manga"
        );

        let chapter = SChapter {
            url: "id1,,my-manga,,ch1,,ch-slug".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            source.chapter_url(&chapter),
            "https://senkuro.me/manga/my-manga/chapters/ch-slug"
        );
    }

    #[tokio::test]
    async fn mirror_preference_switches_base_and_api_url() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let source = Senkuro::new(sites::site("senkognito").unwrap(), net, clock);
        assert_eq!(source.app_id(), APP_ID_SENKOGNITO);
        assert_eq!(source.api_url(), "https://api.senkuro.me/graphql");

        let prefs = source
            .set_preference(0, PrefValue::Text("1".to_owned()))
            .await?;
        assert_eq!(prefs.len(), 1);
        assert_eq!(source.base_url(), "https://senkognito.com");
        assert_eq!(source.api_url(), "https://api.senkognito.com/graphql");
        Ok(())
    }
}
