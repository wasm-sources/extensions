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

const BASE_URL: &str = "https://www.supermegacomics.com";
const SOURCE_ID: i64 = 7_900_982_727_014_582_653;

pub struct Supermega {
    info: SourceInfo,
    net: Net,
}

impl Supermega {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "SUPER MEGA".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("SUPER MEGA ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn create_manga() -> SManga {
        SManga {
            url: "/".to_owned(),
            title: Some("SUPER MEGA".to_owned()),
            thumbnail_url: Some(format!("{BASE_URL}/runningman.png")),
            artist: Some("JohnnySmash".to_owned()),
            author: Some("JohnnySmash".to_owned()),
            description: Some(String::new()),
            genre: None,
            status: 1,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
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

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn request_url(url: &str) -> String {
    Url::parse(url).map_or_else(|_| url.to_owned(), |parsed| parsed.to_string())
}

fn latest_comic_number(doc: &Html, base: &Url) -> i32 {
    let Ok(button_sel) = Selector::parse("[name='bigbuttonprevious']") else {
        return 0;
    };
    doc.select(&button_sel)
        .next()
        .and_then(|button| button.parent().and_then(ElementRef::wrap))
        .and_then(|parent| Url::parse(&abs_url(base, parent, "href")).ok())
        .and_then(|url| {
            url.query_pairs()
                .find(|(key, _)| key == "i")
                .and_then(|(_, value)| value.parse::<i32>().ok())
        })
        .map_or(0, |number| number + 1)
}

#[async_trait]
impl Source for Supermega {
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
        Ok(MangasPage {
            mangas: vec![Self::create_manga()],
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
        Ok(MangasPage {
            mangas: vec![Self::create_manga()],
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        _manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut manga = Self::create_manga();
        manga.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let response = self
            .net
            .send(Request::get(request_url(BASE_URL)))
            .await?
            .success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let doc = Html::parse_document(&response.text());
        let latest = latest_comic_number(&doc, &base);
        let chapters = (1..=latest)
            .rev()
            .map(|number| SChapter {
                url: format!("?i={number}"),
                name: number.to_string(),
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_precision_loss,
                    reason = "chapter_number is f32, same as Kotlin's toFloat()"
                )]
                chapter_number: number as f32,
                scanlator: None,
                date_upload: 0,
                memo: Map::new(),
                ..Default::default()
            })
            .collect();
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(request_url(&Self::chapter_url(chapter))))
            .await?
            .success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let doc = Html::parse_document(&response.text());
        let image_sel = selector("img[border='4']")?;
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
    fn normalizes_a_bare_host_request_to_a_root_path() {
        assert_eq!(
            request_url("https://www.supermegacomics.com?i=541"),
            "https://www.supermegacomics.com/?i=541"
        );
    }

    fn latest_number(html: &str) -> i32 {
        let base = Url::parse(BASE_URL).expect("url");
        latest_comic_number(&Html::parse_document(html), &base)
    }

    #[test]
    fn takes_the_next_comic_number_from_the_previous_button() {
        let html = r#"<a href="index.php?i=540"><img name="bigbuttonprevious"></a>"#;
        assert_eq!(latest_number(html), 541);
    }

    #[test]
    fn defaults_to_zero_without_a_previous_button() {
        assert_eq!(latest_number("<div></div>"), 0);
        let html = r#"<a href="index.php?i=none"><img name="bigbuttonprevious"></a>"#;
        assert_eq!(latest_number(html), 0);
    }
}
