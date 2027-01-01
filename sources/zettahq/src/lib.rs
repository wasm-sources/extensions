#[cfg(target_arch = "wasm32")]
mod wasm;

mod html;

use std::fmt::Write as _;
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

use crate::html::{
    abs_url, abs_url_without_domain, doc_base_url, following_link_text, jsoup_text, parse_selector,
    strip_domain,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://zettahq.com";
const SOURCE_ID: i64 = 4_655_858_297_496_198_897;
const FILTER_HINT: &str = "Toque em 'Redefinir' para carregar os filtros";

pub struct ZettaHQ {
    info: SourceInfo,
    net: Net,
}

impl ZettaHQ {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ZettaHQ".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("ZettaHQ ({})", lang.to_uppercase()),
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

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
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

    async fn parse_mangas_page(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        let card_selector = parse_selector("div.post-item article")?;
        let link_selector = parse_selector("h3 a")?;
        let image_selector = parse_selector("img")?;
        let next_selector = parse_selector(".next.page-numbers")?;

        let mut mangas = Vec::new();
        for card in doc.select(&card_selector) {
            let anchor = card
                .select(&link_selector)
                .next()
                .ok_or_else(|| SourceError::Other("missing h3 a in a post item".to_owned()))?;
            mangas.push(SManga {
                title: Some(jsoup_text(anchor)),
                url: abs_url_without_domain(&base, anchor, "href"),
                thumbnail_url: card
                    .select(&image_selector)
                    .next()
                    .map(|image| abs_url(&base, image, "src"))
                    .filter(|url| !url.is_empty()),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_selector).next().is_some(),
        })
    }

    async fn get_manga_details(&self, path: &str) -> Result<SManga, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{path}")).await?;
        let title_selector = parse_selector("h1")?;
        let cover_selector = parse_selector(".content-container article img:first-child")?;
        let tag_selector = parse_selector(".tags > a.tag")?;
        let strong_selector = parse_selector("strong")?;

        let title = doc
            .select(&title_selector)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing h1".to_owned()))?;
        let thumbnail_url = doc
            .select(&cover_selector)
            .next()
            .map(|image| abs_url(&base, image, "src"))
            .filter(|url| !url.is_empty());
        let genre = doc
            .select(&tag_selector)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", ");
        let author = doc
            .select(&strong_selector)
            .find(|strong| jsoup_text(*strong).to_lowercase().contains("autor"))
            .and_then(following_link_text);

        Ok(SManga {
            title: Some(title),
            thumbnail_url,
            genre: Some(genre),
            author,
            status: 2,
            initialized: true,
            url: strip_domain(base.as_str()),
            ..SManga::default()
        })
    }
}

fn encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(*byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

#[async_trait]
impl Source for ZettaHQ {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: FILTER_HINT.to_owned(),
        }])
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
        self.parse_mangas_page(&format!("{BASE_URL}/page/{page}"))
            .await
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
        let url = format!("{BASE_URL}/page/{page}?s={}", encode_component(query));
        self.parse_mangas_page(&url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut updated_manga = if fetch_details {
            self.get_manga_details(&manga.url).await?
        } else {
            manga.clone()
        };
        updated_manga.initialized = true;
        let chapter = SChapter {
            name: "Capítulo Único".to_owned(),
            url: manga.url,
            ..SChapter::default()
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: vec![chapter],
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
        let (doc, base) = self.get_doc(&Self::chapter_url(chapter)).await?;
        let image_selector = parse_selector(".content-container article img")?;
        Ok(doc
            .select(&image_selector)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "src")).filter(|url| !url.is_empty()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popular_uses_the_page_path() {
        assert_eq!(
            format!("{BASE_URL}/page/{page}", page = 2),
            "https://zettahq.com/page/2"
        );
    }

    #[test]
    fn search_encodes_the_query() {
        assert_eq!(
            format!("{BASE_URL}/page/1?s={}", encode_component("amor à noite")),
            "https://zettahq.com/page/1?s=amor%20%C3%A0%20noite"
        );
        assert_eq!(encode_component("love"), "love");
    }

    #[test]
    fn strip_domain_keeps_the_manga_path() -> Result<(), SourceError> {
        let base = Url::parse("https://zettahq.com/uninvited-visitor-late-at-night/")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        assert_eq!(
            strip_domain(base.as_str()),
            "/uninvited-visitor-late-at-night/"
        );
        Ok(())
    }
}
