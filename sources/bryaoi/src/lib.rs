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

const BASE_URL: &str = "https://bryaoi.com";
const SOURCE_ID: i64 = 3_480_299_458_405_323_329;

pub struct BRYaoi {
    info: SourceInfo,
    net: Net,
}

impl BRYaoi {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "BR Yaoi".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("BR Yaoi ({})", lang.to_uppercase()),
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

    fn search_url(page: i32, query: &str) -> Result<Url, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/yaoi/page/{page}"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut().append_pair("s", query);
        Ok(url)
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
    elements.map(jsoup_text).collect::<Vec<_>>().join(", ")
}

fn elements_text_lines<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> String {
    elements.map(jsoup_text).collect::<Vec<_>>().join(
        "
",
    )
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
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

fn substring_after<'a>(value: &'a str, marker: &str) -> &'a str {
    value
        .find(marker)
        .map_or(value, |index| &value[index + marker.len()..])
}

fn substring_before_last<'a>(value: &'a str, marker: &str) -> &'a str {
    value.rfind(marker).map_or(value, |index| &value[..index])
}

fn manga_title(heading: &str) -> String {
    substring_before_last(substring_after(heading, "Ler"), "Online")
        .trim()
        .to_owned()
}

#[async_trait]
impl Source for BRYaoi {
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
        self.search(page, "", &[]).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .fetch_document(Self::search_url(page, query)?.as_str())
            .await?;
        let item_sel = selector(".listagem .item a")?;
        let title_sel = selector("h2")?;
        let image_sel = selector("img")?;
        let mangas = doc
            .select(&item_sel)
            .map(|element| SManga {
                title: element.select(&title_sel).next().map(jsoup_text),
                thumbnail_url: element
                    .select(&image_sel)
                    .next()
                    .map(|image| abs_url(&base, image, "src")),
                url: url_without_domain(&abs_url(&base, element, "href")),
                artist: None,
                author: None,
                description: None,
                genre: None,
                status: 0,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: Map::new(),
                ..Default::default()
            })
            .collect();
        let next_sel = selector(".next.page-numbers")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_sel).next().is_some(),
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::manga_url(&manga)))
            .await?
            .success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let doc = Html::parse_document(&response.text());

        let heading_sel = selector("h1")?;
        let title = doc
            .select(&heading_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("manga title not found".to_owned()))?;
        let cover_sel = selector(".serie-capa img")?;
        let paragraph_sel = selector(".serie-texto p")?;
        let genre_sel = selector(".serie-infos a")?;
        let manga = SManga {
            title: Some(manga_title(&title)),
            thumbnail_url: doc
                .select(&cover_sel)
                .next()
                .map(|image| abs_url(&base, image, "src")),
            description: Some(elements_text_lines(doc.select(&paragraph_sel))),
            genre: Some(elements_text(doc.select(&genre_sel))),
            url: url_without_domain(base.as_str()),
            artist: None,
            author: None,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        };

        let chapter_sel = selector(".capitulos a")?;
        let mut chapters: Vec<SChapter> = doc
            .select(&chapter_sel)
            .map(|element| SChapter {
                url: url_without_domain(&abs_url(&base, element, "href")),
                name: jsoup_text(element),
                chapter_number: -1.0,
                scanlator: None,
                date_upload: 0,
                memo: Map::new(),
                ..Default::default()
            })
            .collect();
        chapters.reverse();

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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.fetch_document(&Self::chapter_url(chapter)).await?;
        let image_sel = selector("#images_all img")?;
        Ok(doc
            .select(&image_sel)
            .enumerate()
            .map(|(index, element)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, element, "src")),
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
    fn trims_the_reader_site_title_down_to_the_manga_name() {
        assert_eq!(manga_title("Ler Beijo de Anjo Online"), "Beijo de Anjo");
        assert_eq!(
            manga_title("Ler O Melhor Atirador Online"),
            "O Melhor Atirador"
        );
        assert_eq!(manga_title("Something Else"), "Something Else");
    }

    #[test]
    fn builds_the_search_url_with_the_query_parameter() {
        assert_eq!(
            BRYaoi::search_url(1, "").expect("url").as_str(),
            "https://bryaoi.com/yaoi/page/1?s="
        );
        assert_eq!(
            BRYaoi::search_url(2, "love").expect("url").as_str(),
            "https://bryaoi.com/yaoi/page/2?s=love"
        );
    }

    #[test]
    fn strips_the_site_origin_from_links() {
        assert_eq!(
            url_without_domain("https://bryaoi.com/yaoi/beijo-de-anjo-online/"),
            "/yaoi/beijo-de-anjo-online/"
        );
    }
}
