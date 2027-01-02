mod dto;
mod filters;
mod markdown;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use percent_encoding::percent_decode_str;
use serde::de::DeserializeOwned;
use tokio::sync::{Mutex as AsyncMutex, mpsc::Sender};
use url::Url;

use crate::dto::{Chapter, ChapterPages, Work, Works, memo_id};
use crate::filters::{FilterData, Filters, POPULAR, Search};

const BASE_URL: &str = "https://baozinho.com";
const REFERER: &str = "https://baozinho.com/";
const API_URL: &str = "https://api.baozinho.com";
const FILTER_TTL_MS: i64 = 3 * 24 * 60 * 60 * 1000;

pub struct Baozinho {
    info: SourceInfo,
    net: Net,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    filters: AsyncMutex<Filters>,
    preferences: Mutex<Preferences>,
}

#[derive(Default)]
struct Preferences {
    hide_paid: bool,
    email: Option<String>,
    password: Option<String>,
}

impl Preferences {
    fn has_credentials(&self) -> bool {
        self.email.as_deref().is_some_and(|s| !s.trim().is_empty())
            && self.password.as_deref().is_some_and(|s| !s.is_empty())
    }

    fn list(&self) -> Vec<Preference> {
        let email = self
            .email
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let password_set = self.password.as_deref().is_some_and(|s| !s.is_empty());
        vec![
            Preference::SwitchPreference {
                key: Some("hide_paid_chapters".into()),
                title: Some("Ocultar capítulos pagos".into()),
                summary: Some("Esconde da lista os capítulos pagos que a sua conta não liberou. Vale a partir da próxima atualização da obra.".into()),
                visible: true,
                enabled: true,
                current_value: Some(self.hide_paid),
                default: false,
            },
            text_preference("login_email", "E-mail", email.unwrap_or("Não definido"), self.email.as_deref()),
            text_preference(
                "login_password",
                "Senha",
                if password_set { "Definida (••••••••)" } else { "Não definida" },
                self.password.as_deref(),
            ),
        ]
    }
}

fn text_preference(key: &str, title: &str, summary: &str, value: Option<&str>) -> Preference {
    Preference::EditTextPreference {
        key: Some(key.into()),
        title: Some(title.into()),
        summary: Some(summary.into()),
        visible: true,
        enabled: true,
        current_value: value.map(str::to_owned),
        default: None,
        dialog_title: None,
        dialog_message: None,
        text: value.map(str::to_owned),
    }
}

impl Baozinho {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            info: SourceInfo {
                id: 3_067_506_059_118_108_232,
                name: "Baozinho".into(),
                lang: lang.into(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Baozinho ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.into()),
                home_url: Some(BASE_URL.into()),
            },
            net,
            now,
            filters: AsyncMutex::default(),
            preferences: Mutex::default(),
        }
    }

    async fn get<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(xhr(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_works(&self, url: String) -> Result<MangasPage, SourceError> {
        Ok(self.get::<Works>(url).await?.into_page())
    }

    async fn fetch_work(&self, slug: &str) -> Result<Work, SourceError> {
        let url = Url::parse(&format!("{API_URL}/obras/slug/{slug}"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        self.get(url.into()).await
    }

    async fn fetch_filters(&self) -> Result<FilterData, SourceError> {
        let (tags, formats) = tokio::try_join!(
            self.get(format!("{API_URL}/tags")),
            self.get(format!("{API_URL}/formatos")),
        )?;
        Ok(FilterData::new(tags, formats))
    }

    async fn fetch_chapters(&self, id: i32, slug: &str) -> Result<Vec<SChapter>, SourceError> {
        let chapters: Vec<Chapter> = self.get(format!("{API_URL}/capitulos/obra/{id}")).await?;
        let prefs = self
            .preferences
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let hide_paid = prefs.hide_paid && !prefs.has_credentials();
        drop(prefs);
        Ok(chapters
            .into_iter()
            .filter(|chapter| !hide_paid || chapter.free)
            .map(|chapter| chapter.into_chapter(slug))
            .collect())
    }

    async fn search_url(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let mut mangas = Vec::new();
        if let Some(slug) = work_slug(url) {
            mangas.push(self.fetch_work(&slug).await?.into_manga());
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn fetch_image_bytes(&self, url: &str) -> Result<Fetched, SourceError> {
        let request = Request::get(url)
            .header("Referer", REFERER)
            .header("Sec-Fetch-Mode", "no-cors")
            .header("Sec-Fetch-Dest", "image");
        Ok(self.net.send(request).await?.success()?.into_fetched())
    }
}

#[async_trait]
impl Source for Baozinho {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut cache = self.filters.lock().await;
        let filters = cache.list();
        if cache.should_fetch((self.now)()) {
            let data = self.fetch_filters().await.ok();
            cache.finish_fetch(data, (self.now)());
            drop(cache);
        }
        Ok(filters)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self
            .preferences
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        let mut prefs = self
            .preferences
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match (position, value) {
            (0, PrefValue::Bool(value)) => prefs.hide_paid = value,
            (1, PrefValue::Text(value)) => prefs.email = Some(value),
            (2, PrefValue::Text(value)) => prefs.password = Some(value),
            _ => {}
        }
        Ok(prefs.list())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_works(Search::new(POPULAR).url(page, "")).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_works(Search::new("atualizadas").url(page, ""))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return self.search_url(&url).await;
        }
        let url = self.filters.lock().await.search(filters)?.url(page, query);
        self.fetch_works(url).await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(SourceError::Other("getMangaUpdate called with nothing to fetch (fetchDetails=false, fetchChapters=false)".into()));
        }
        let known_id = memo_id(&manga.memo).and_then(|id| id.parse().ok());
        let slug = &manga.url;
        let (work, chapters) = if let Some(id) = known_id {
            tokio::try_join!(
                async {
                    if fetch_details {
                        self.fetch_work(slug).await.map(Some)
                    } else {
                        Ok(None)
                    }
                },
                async {
                    if fetch_chapters {
                        self.fetch_chapters(id, slug).await
                    } else {
                        Ok(chapters)
                    }
                },
            )?
        } else {
            let work = self.fetch_work(slug).await?;
            let chapters = if fetch_chapters {
                self.fetch_chapters(work.id, slug).await?
            } else {
                chapters
            };
            (Some(work), chapters)
        };
        if let Some(work) = work {
            if fetch_details {
                manga = work.into_manga();
                manga.initialized = true;
            } else {
                manga.memo = work.into_manga().memo;
            }
        }
        Ok(MangaUpdate {
            manga,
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
            manga.map(|manga| public_url(&manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(public_url(&chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let Some(id) = memo_id(&chapter.memo) else {
            return Ok(Vec::new());
        };
        let pages = self
            .get::<ChapterPages>(format!("{API_URL}/capitulos/{id}"))
            .await?
            .into_pages();
        if pages.is_empty()
            && self
                .preferences
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .has_credentials()
        {
            return Err(SourceError::Other(
                "O login do Baozinho requer Cloudflare Turnstile em uma WebView.".into(),
            ));
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.fetch_image_bytes(&self.image_url(page).await?).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_image_bytes(url).await
    }
}

fn xhr(url: String) -> Request {
    Request::get(url)
        .header("Referer", REFERER)
        .header("Origin", BASE_URL)
        .header("Accept", "*/*")
        .header("Sec-Fetch-Site", "same-site")
        .header("Sec-Fetch-Mode", "cors")
        .header("Sec-Fetch-Dest", "empty")
}

fn public_url(path: &str) -> String {
    format!("{BASE_URL}/obras/{path}")
}

fn work_slug(url: &Url) -> Option<std::borrow::Cow<'_, str>> {
    let mut segments = url.path_segments()?;
    if percent_decode_str(segments.next()?).decode_utf8_lossy() != "obras" {
        return None;
    }
    let slug = segments.next().filter(|slug| !slug.is_empty())?;
    Some(percent_decode_str(slug).decode_utf8_lossy())
}

#[cfg(target_arch = "wasm32")]
mod wasm;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_links_use_the_decoded_second_path_segment() {
        let chapter =
            Url::parse("https://baozinho.com/%6Fbras/obra%20nova/capitulo-2?foo=bar").unwrap();
        assert_eq!(work_slug(&chapter).as_deref(), Some("obra nova"));
        let root = Url::parse("https://baozinho.com/obras/").unwrap();
        assert_eq!(work_slug(&root), None);
    }
}
