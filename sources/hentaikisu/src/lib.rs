use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{
    abs_url, doc_base_url, find_tag_container_with, jsoup_text, own_text, parse_selector,
    strip_domain,
};
use crate::page::parse_pages;

mod html;
mod page;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentaikisu.com";

#[derive(Deserialize)]
struct Dto {
    id: String,
    title: String,
    img: String,
}

impl Dto {
    fn into_manga(self) -> SManga {
        SManga {
            url: format!("/g/{}", self.id),
            title: Some(self.title),
            thumbnail_url: Some(self.img),
            ..SManga::default()
        }
    }
}

pub struct HentaiKisu {
    info: SourceInfo,
    net: Net,
}

impl HentaiKisu {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 5_345_672_200_867_563_334,
                name: "HentaiKisu".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("HentaiKisu ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url, String), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let final_url = response.url.clone();
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &final_url)?;
        Ok((doc, base, final_url))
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

fn parse_popular(body: &[u8]) -> Result<MangasPage, SourceError> {
    let list: Vec<Dto> = serde_json::from_slice(body)
        .map_err(|error| SourceError::Other(format!("json: {error}")))?;
    let mangas: Vec<SManga> = list.into_iter().map(Dto::into_manga).collect();
    Ok(MangasPage {
        has_next_page: !mangas.is_empty(),
        mangas,
    })
}

fn parse_search(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let links = parse_selector("div.book-list a")?;
    let title = parse_selector("div.book-description p")?;
    let image = parse_selector("img.lozad")?;
    Ok(doc
        .select(&links)
        .filter_map(|element| {
            let heading = element.select(&title).next()?;
            Some(SManga {
                url: strip_domain(&abs_url(base, element, "href")),
                title: Some(jsoup_text(heading)),
                thumbnail_url: element
                    .select(&image)
                    .next()
                    .map(|img| abs_url(base, img, "data-src")),
                ..SManga::default()
            })
        })
        .collect())
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = doc
        .select(&parse_selector("div#info h1")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let tag_links = parse_selector("span.tags a.tag")?;
    let genres: Vec<String> = find_tag_container_with(doc, "Categories:")
        .map_or_else(Vec::new, |container| {
            container.select(&tag_links).map(own_text).collect()
        });
    Ok(SManga {
        title: Some(jsoup_text(title)),
        thumbnail_url: doc
            .select(&parse_selector("div#cover img")?)
            .next()
            .map(|img| abs_url(base, img, "src")),
        artist: tag_text(doc, "Artist:")?,
        author: tag_text(doc, "Group:")?,
        genre: Some(genres.join(", ")),
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        ..SManga::default()
    })
}

fn tag_text(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let selector = parse_selector("span.tags")?;
    Ok(find_tag_container_with(doc, label)
        .and_then(|container| container.select(&selector).next())
        .map(jsoup_text))
}

#[async_trait]
impl Source for HentaiKisu {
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let response = self
            .net
            .send(Request::get(format!(
                "{BASE_URL}/backend/infinite.index.php?p={page}"
            )))
            .await?
            .success()?;
        parse_popular(&response.body)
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
        let encoded: String = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("s", query)
            .finish()
            .replace('+', "%20");
        let (doc, base, _) = self.get_doc(format!("{BASE_URL}/search?{encoded}")).await?;
        Ok(MangasPage {
            mangas: parse_search(&doc, &base)?,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base, final_url) = self.get_doc(Self::manga_url(&manga)).await?;
        let chapter_url = path_of(&final_url);
        Ok(MangaUpdate {
            manga: updated(parse_details(&doc, &base)?),
            chapters: vec![SChapter {
                url: chapter_url,
                name: "Chapter".to_owned(),
                date_upload: 0,
                ..SChapter::default()
            }],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let read_url = chapter.url.replace("/g/", "/read/");
        let (doc, _, _) = self.get_doc(format!("{BASE_URL}{read_url}")).await?;
        parse_pages(&doc)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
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

fn path_of(url: &str) -> String {
    Url::parse(url).map_or_else(|_| url.to_owned(), |parsed| parsed.path().to_owned())
}

fn updated(mut manga: SManga) -> SManga {
    manga.initialized = true;
    manga
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popular_json_becomes_mangas() {
        let body =
            br#"[{"id":"12345","title":"A Title","img":"https://example.com/covers/1.jpg"}]"#;
        let page = parse_popular(body).expect("json");
        assert_eq!(page.mangas.len(), 1);
        assert_eq!(page.mangas.first().unwrap().url, "/g/12345");
        assert_eq!(
            page.mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://example.com/covers/1.jpg")
        );
        assert!(page.has_next_page);
    }

    #[test]
    fn an_empty_page_has_no_next_page() {
        assert!(!parse_popular(b"[]").expect("json").has_next_page);
    }

    #[test]
    fn chapter_paths_are_taken_from_the_final_url() {
        assert_eq!(path_of("https://hentaikisu.com/g/12345"), "/g/12345");
        assert_eq!(path_of("https://hentaikisu.com/g/12345?x=1"), "/g/12345");
    }

    #[test]
    fn urls_lose_the_domain() {
        assert_eq!(strip_domain("https://hentaikisu.com/g/12345"), "/g/12345");
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
