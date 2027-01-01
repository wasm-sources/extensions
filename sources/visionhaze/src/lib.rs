mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use scraper::{ElementRef, Html};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, doc_base_url, elements_text, jsoup_text, parse_selector, strip_domain};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.visionhaze.com";
const SOURCE_ID: i64 = 3_416_472_212_573_239_071;
const BANNER_URL: &str = "https://www.visionhaze.com/_assets/media/banners/banner0.png";
const STATUS_UNKNOWN: i32 = 0;

pub struct Visionhaze {
    info: SourceInfo,
    net: Net,
}

impl Visionhaze {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Vision Haze".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Vision Haze ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn archive(&self) -> Result<(Html, Url), SourceError> {
        let response: Response = self
            .net
            .send(Request::get(format!("{BASE_URL}/archive/")))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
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

fn manga() -> SManga {
    SManga {
        url: "/".to_owned(),
        title: Some("Vision Haze".to_owned()),
        thumbnail_url: Some(BANNER_URL.to_owned()),
        author: Some("Yttrium".to_owned()),
        artist: None,
        description: None,
        genre: None,
        status: STATUS_UNKNOWN,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    }
}

fn archive_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let archive_sel = parse_selector(".archive")?;
    let payload_sel = parse_selector(".archivepayload")?;
    let bold_sel = parse_selector("b")?;
    let link_sel = parse_selector("a")?;
    let titles: Vec<String> = doc
        .select(&archive_sel)
        .map(|el| elements_text(el.select(&bold_sel)))
        .collect();
    let payloads: Vec<ElementRef<'_>> = doc.select(&payload_sel).collect();
    let mut chapters = Vec::new();
    for (title, payload) in titles.iter().zip(payloads) {
        for link in payload.select(&link_sel) {
            let url = strip_domain(&abs_url(base, link, "href"));
            let page_num = jsoup_text(link);
            chapters.push(SChapter {
                url,
                name: format!("Page {page_num} - {title}"),
                chapter_number: -1.0,
                scanlator: None,
                date_upload: 0,
                memo: Map::new(),
                ..Default::default()
            });
        }
    }
    chapters.reverse();
    Ok(chapters)
}

fn page_number(chapter_url: &str) -> Option<i32> {
    let (_, tail) = chapter_url.rsplit_once("?p=").unwrap_or(("", chapter_url));
    tail.parse::<i32>().ok()
}

#[async_trait]
impl Source for Visionhaze {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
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
            mangas: vec![manga()],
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
            mangas: vec![manga()],
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let (doc, base) = self.archive().await?;
        Ok(MangaUpdate {
            manga,
            chapters: archive_chapters(&doc, &base)?,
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
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let Some(page) = page_number(&chapter.url) else {
            return Ok(Vec::new());
        };
        let formatted = format!("{:0>3}", page.to_string());
        Ok(vec![Page {
            index: 0,
            url: String::new(),
            image_url: Some(format!("{BASE_URL}/comic/p{formatted}.png")),
            music_key: None,
        }])
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Err(SourceError::Unsupported),
        }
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
    fn page_number_is_the_query_value_after_p() {
        assert_eq!(page_number("/?p=200"), Some(200));
        assert_eq!(page_number("/"), None);
        assert_eq!(page_number("/?p=x"), None);
    }

    #[test]
    fn chapter_links_drop_the_domain() {
        let base = Url::parse("https://www.visionhaze.com/archive/").expect("base");
        assert_eq!(strip_domain("https://www.visionhaze.com/?p=1"), "/?p=1");
        assert_eq!(
            strip_domain(base.join("../?p=49").expect("join").as_str()),
            "/?p=49"
        );
    }
}
