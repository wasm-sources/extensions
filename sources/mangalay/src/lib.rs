#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "http://mangalay.blogspot.com";
const SOURCE_ID: i64 = 7_859_511_511_298_731_707;
const LIST_URL: &str = "/2013/04/daftar-baca-komik_20.html";

pub struct Mangalay {
    info: SourceInfo,
    net: Net,
}

impl Mangalay {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Mangalay".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Mangalay ({})", lang.to_uppercase()),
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

    async fn fetch_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((Html::parse_document(&response.text()), base))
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn elements_text<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> String {
    elements
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn elements_abs_attr<'a>(
    base: &Url,
    mut elements: impl Iterator<Item = ElementRef<'a>>,
    attr: &str,
) -> String {
    elements
        .find_map(|element| {
            let resolved = abs_url(base, element, attr);
            (!resolved.is_empty()).then_some(resolved)
        })
        .unwrap_or_default()
}

fn url_without_domain(value: &str) -> String {
    let trimmed = value.trim();
    if let Ok(url) = Url::parse(trimmed) {
        let mut path = url.path().to_owned();
        if let Some(query) = url.query() {
            path.push('?');
            path.push_str(query);
        }
        path
    } else if trimmed.starts_with('/') {
        trimmed.to_owned()
    } else {
        format!("/{trimmed}")
    }
}

fn image_urls(doc: &Html, base: &Url) -> Result<Vec<String>, SourceError> {
    let image_sel = selector(".separator img")?;
    Ok(doc
        .select(&image_sel)
        .map(|element| abs_url(base, element, "src"))
        .collect())
}

#[async_trait]
impl Source for Mangalay {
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
        let (doc, base) = self
            .fetch_document(&format!("{BASE_URL}{LIST_URL}"))
            .await?;
        let table_sel = selector(".post-body table")?;
        let link_sel = selector("a")?;
        let caption_sel = selector(".tr-caption")?;
        let image_sel = selector("img")?;
        let mut mangas = Vec::new();
        for table in doc.select(&table_sel) {
            let Some(link) = table.select(&link_sel).next() else {
                continue;
            };
            mangas.push(SManga {
                url: url_without_domain(&abs_url(&base, link, "href")),
                title: Some(elements_text(table.select(&caption_sel))),
                thumbnail_url: Some(elements_abs_attr(&base, table.select(&image_sel), "src")),
                artist: None,
                author: None,
                description: None,
                genre: None,
                status: 0,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: Map::new(),
                ..Default::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        _query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        manga.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let (doc, base) = self.fetch_document(&Self::manga_url(&manga)).await?;
        let link_sel = selector(".post-body span > a")?;
        let bold_sel = selector("b")?;
        let chapter_list = doc
            .select(&link_sel)
            .map(|element| SChapter {
                url: url_without_domain(&abs_url(&base, element, "href")),
                name: elements_text(element.select(&bold_sel)),
                chapter_number: -1.0,
                scanlator: None,
                date_upload: 0,
                memo: Map::new(),
                ..Default::default()
            })
            .collect();
        Ok(MangaUpdate {
            manga,
            chapters: chapter_list,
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
        let (doc, base) = self.fetch_document(&Self::chapter_url(chapter)).await?;
        let mut urls = image_urls(&doc, &base)?;
        urls.pop();
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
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

    #[test]
    fn strips_the_site_origin_from_absolute_links() {
        assert_eq!(
            url_without_domain(
                "http://mangalay.blogspot.com/2013/04/list-baca-komik-worst-gaiden-bahasa.html"
            ),
            "/2013/04/list-baca-komik-worst-gaiden-bahasa.html"
        );
        assert_eq!(url_without_domain("/2013/04/x.html"), "/2013/04/x.html");
    }

    #[test]
    fn joins_element_texts_with_single_spaces() {
        let html = Html::parse_fragment("<b>Demons <span>scans</span></b>");
        let bold = selector("b").expect("selector");
        assert_eq!(elements_text(html.select(&bold)), "Demons scans");
    }
}
