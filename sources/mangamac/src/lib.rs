#[cfg(target_arch = "wasm32")]
mod wasm;

mod filters;
mod html;
mod markdown;
mod parse;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::{
    GENRES, SORTS, STATUSES, TYPES, catalogs, genre_part, sort_part, status_part,
};
use crate::html::doc_base_url;
use crate::parse::{has_next_page, parse_chapters, parse_details, parse_pages, parse_results};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangamac.com";
const BASE_HOST: &str = "mangamac.com";
const SOURCE_ID: i64 = 1_177_805_345_796_737_831;
const SOURCE_NAME: &str = "MangaMAC";

pub struct MangaMAC {
    info: SourceInfo,
    net: Net,
}

impl MangaMAC {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
    }

    async fn catalog(
        &self,
        page: i32,
        sort: &str,
        catalogs: &[&str],
        query: &str,
        genre: &str,
        status: &str,
    ) -> Result<MangasPage, SourceError> {
        let mut mangas = Vec::new();
        let mut has_next = false;
        for catalog in catalogs {
            let mut url = Url::parse(&format!("{BASE_URL}/{catalog}"))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            {
                let mut pairs = url.query_pairs_mut();
                if !query.is_empty() {
                    pairs.append_pair("search", query);
                }
                if !genre.is_empty() {
                    pairs.append_pair("genre", genre);
                }
                if !status.is_empty() {
                    pairs.append_pair("status", status);
                }
                pairs.append_pair("sort", sort);
                pairs.append_pair("page", &page.to_string());
            }
            let (document, base) = self.get_document(url.into()).await?;
            mangas.extend(parse_results(&document, &base)?);
            has_next = has_next_page(&document)? || has_next;
        }
        Ok(MangasPage {
            mangas,
            has_next_page: has_next,
        })
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some(BASE_HOST) {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().into_iter().flatten().collect();
        let Some(slug) = segments.get(1).filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let path = match segments.first() {
            Some(&"manga" | &"webtoon") => format!(
                "/{}/{}",
                segments.first().copied().unwrap_or_default(),
                slug
            ),
            Some(&"oku") => {
                let slug = if segments.len() > 2 {
                    (*slug).to_owned()
                } else {
                    slug.split_once("-bolum-")
                        .map_or_else(|| (*slug).to_owned(), |(head, _)| head.to_owned())
                };
                format!("/manga/{slug}")
            }
            Some(&"oku-webtoon") => format!("/webtoon/{slug}"),
            _ => return Ok(None),
        };
        let manga = SManga {
            url: path,
            ..SManga::default()
        };
        let update = self.manga_update(manga, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
    }
}

#[async_trait]
impl Source for MangaMAC {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let select = |name: &str, values: &[&str], default: i32| Filter::Select {
            name: name.to_owned(),
            values: values.iter().map(|value| (*value).to_owned()).collect(),
            default,
        };
        Ok(vec![
            select("Tür", TYPES, 0),
            select(
                "Türler",
                &GENRES.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
                0,
            ),
            select(
                "Durum",
                &STATUSES.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
                0,
            ),
            select(
                "Sırala",
                &SORTS.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
                1,
            ),
        ])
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.catalog(page, "popular", &catalogs(0), "", "", "")
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.catalog(page, "updated", &catalogs(0), "", "", "")
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = self.manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let mut type_state = 0;
        let mut sort_state = 1;
        let mut genre = String::new();
        let mut status = String::new();
        for change in filters {
            let Some(state) = change
                .select_state
                .and_then(|state| usize::try_from(state).ok())
            else {
                continue;
            };
            match change.position {
                0 => type_state = state,
                1 => genre_part(state).clone_into(&mut genre),
                2 => status_part(state).clone_into(&mut status),
                3 => sort_state = state,
                _ => {}
            }
        }
        self.catalog(
            page,
            sort_part(sort_state),
            &catalogs(type_state),
            query.trim(),
            &genre,
            &status,
        )
        .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_document(Self::manga_url(&manga)).await?;
        let mut details = parse_details(&document, &base, &manga.url)?;
        details.initialized = true;
        let chapters = parse_chapters(&document, &base)?;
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self.get_document(Self::chapter_url(chapter)).await?;
        parse_pages(&document, &base)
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
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}
