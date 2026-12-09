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

const BASE_URL: &str = "https://imanevilgod.com";
const SOURCE_ID: i64 = 7_749_515_081_735_994_760;
const DESCRIPTION: &str = "Across the realms, the manliest and most handsome evil god in history! Xie Yan crosses over and falls into the vixen's lair...";

pub struct IAmAnEvilGod {
    info: SourceInfo,
    net: Net,
}

impl IAmAnEvilGod {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "I'm An Evil God".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("I'm An Evil God ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn create_manga() -> SManga {
        SManga {
            url: "/".to_owned(),
            title: Some("I'm An Evil God".to_owned()),
            thumbnail_url: None,
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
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

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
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

fn page_image_url(base: &Url, element: ElementRef<'_>) -> String {
    let src = abs_url(base, element, "src");
    if src.is_empty() {
        abs_url(base, element, "data-src")
    } else {
        src
    }
}

#[async_trait]
impl Source for IAmAnEvilGod {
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
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::manga_url(&Self::create_manga())))
            .await?
            .success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let doc = Html::parse_document(&response.text());

        let image_meta_sel = selector("meta[property=\"og:image\"]")?;
        let manga = SManga {
            url: "/".to_owned(),
            title: Some("I'm An Evil God".to_owned()),
            thumbnail_url: doc
                .select(&image_meta_sel)
                .next()
                .map(|element| element.attr("content").unwrap_or_default().to_owned()),
            artist: None,
            author: None,
            description: Some(DESCRIPTION.to_owned()),
            genre: None,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
        };

        let link_sel = selector("p.has-medium-font-size a[href*=\"imanevilgod.com\"]")?;
        let chapters = doc
            .select(&link_sel)
            .enumerate()
            .map(|(index, element)| SChapter {
                url: url_without_domain(&abs_url(&base, element, "href")),
                name: jsoup_text(element),
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "chapter_number is f32, same as Kotlin's toFloat()"
                )]
                chapter_number: index as f32,
                scanlator: None,
                date_upload: 0,
                memo: Map::new(),
            })
            .collect();

        Ok(MangaUpdate { manga, chapters })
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
        let response = self
            .net
            .send(Request::get(Self::chapter_url(chapter)))
            .await?
            .success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let doc = Html::parse_document(&response.text());
        let image_sel = selector("div.entry-content img")?;
        Ok(doc
            .select(&image_sel)
            .enumerate()
            .map(|(index, element)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page_image_url(&base, element)),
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
            let _ = tx.send(100).await;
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
    fn strips_the_site_origin_from_chapter_links() {
        assert_eq!(
            url_without_domain("https://imanevilgod.com/im-an-evil-god-manhua-chapter-567/"),
            "/im-an-evil-god-manhua-chapter-567/"
        );
        assert_eq!(url_without_domain("/chapter-1/"), "/chapter-1/");
    }

    #[test]
    fn falls_back_to_the_data_src_attribute() {
        let base = Url::parse(BASE_URL).expect("url");
        let doc = Html::parse_fragment(
            r#"<div class="entry-content">
                <img src="">
                <img data-src="/chapter/2.webp">
            </div>"#,
        );
        let image_sel = selector("div.entry-content img").expect("selector");
        let urls: Vec<String> = doc
            .select(&image_sel)
            .map(|element| page_image_url(&base, element))
            .collect();
        assert_eq!(
            urls,
            vec![
                String::new(),
                "https://imanevilgod.com/chapter/2.webp".to_owned()
            ]
        );
    }
}
