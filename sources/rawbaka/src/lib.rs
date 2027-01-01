#[cfg(target_arch = "wasm32")]
mod wasm;

mod html;
mod parse;
mod tiles;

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

use crate::html::{abs_url, doc_base_url, jsoup_text, selector, strip_domain};
use crate::parse::{cover_url, decode_reader_state, parse_chapters, parse_details};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://rawbaka.site";
const SOURCE_ID: i64 = 6_022_634_600_056_613_514;

pub struct RawBaka {
    info: SourceInfo,
    net: Net,
}

impl RawBaka {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "RawBaka".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("RawBaka ({})", lang.to_uppercase()),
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

    fn encoded_url(url: &str) -> Result<String, SourceError> {
        Url::parse(url)
            .map(Into::into)
            .map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
    }

    async fn manga_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_doc(url).await?;
        let cards = selector("div.manga-grid article.manga-card, article.search-result-card")?;
        let links = selector("h2 a, h3 a")?;
        let covers = selector("a.cover img")?;
        let mut mangas = Vec::new();
        for card in document.select(&cards) {
            let link = card
                .select(&links)
                .next()
                .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, link, "href")),
                title: Some(jsoup_text(link)),
                thumbnail_url: card
                    .select(&covers)
                    .next()
                    .and_then(|cover| cover_url(&base, cover)),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: document
                .select(&selector("a.next.page-numbers")?)
                .next()
                .is_some(),
        })
    }

    pub async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let mut segments = url.path_segments().into_iter().flatten();
        if segments.next() != Some("manga") {
            return Ok(None);
        }
        let Some(slug) = segments.next().filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/manga/{slug}/"),
            ..SManga::default()
        };
        let update = self.manga_update(manga, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
    }
}

fn query_value(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

fn search_url(page: i32, query: &str) -> String {
    let root = if page > 1 {
        format!("{BASE_URL}/page/{page}/?")
    } else {
        format!("{BASE_URL}/?")
    };
    format!("{root}s={}&post_type=manga", query_value(query.trim()))
}

fn tile_order(raw_url: &str) -> Result<Option<Vec<u32>>, SourceError> {
    let Ok(url) = Url::parse(raw_url) else {
        return Ok(None);
    };
    let Some(fragment) = url.fragment() else {
        return Ok(None);
    };
    let order = fragment
        .split(',')
        .map(|tile| {
            tile.parse::<u32>()
                .map_err(|error| SourceError::Other(format!("invalid tile order: {error}")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(order))
}

#[async_trait]
impl Source for RawBaka {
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = if page > 1 {
            format!("{BASE_URL}/manga/page/{page}/")
        } else {
            format!("{BASE_URL}/manga/")
        };
        self.manga_list(&url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(&format!("{BASE_URL}/?latest_page={page}"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            return self.popular(page).await;
        }
        self.manga_list(&search_url(page, query)).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = Self::encoded_url(&Self::manga_url(&manga))?;
        let (document, base) = self.get_doc(&url).await?;
        Ok(MangaUpdate {
            manga: parse_details(&document, &base, manga)?,
            chapters: parse_chapters(&document, &base)?,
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
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = Self::encoded_url(&Self::chapter_url(chapter))?;
        let (document, base) = self.get_doc(&url).await?;
        let Some(state) = document.select(&selector("script.mr-state")?).next() else {
            return Ok(document
                .select(&selector("div.reader-images img")?)
                .enumerate()
                .map(|(index, image)| Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(abs_url(&base, image, "src")),
                    music_key: None,
                })
                .collect());
        };
        let images = decode_reader_state(state.text().collect::<String>().trim())?;
        document
            .select(&selector("div.reader-images figure.mr-page")?)
            .enumerate()
            .map(|(index, figure)| {
                let key = figure.attr("data-r").unwrap_or_default();
                let image_url = images.get(key).cloned().ok_or_else(|| {
                    SourceError::Other(format!("reader state has no image {key}"))
                })?;
                Ok(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                })
            })
            .collect()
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
        let url = self.image_url(page).await?;
        let order = tile_order(&url)?;
        let mut response = self.net.send(Request::get(url)).await?.success()?;
        if let Some(order) = order {
            response.body = tiles::descramble_jpeg(&response.body, &order)?;
            response.headers.retain(|(name, _)| {
                !name.eq_ignore_ascii_case("content-length")
                    && !name.eq_ignore_ascii_case("content-type")
            });
            response
                .headers
                .push(("content-type".to_owned(), "image/jpeg".to_owned()));
        }
        let fetched = response.into_fetched();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_urls_pages_and_encodes_the_query() {
        assert_eq!(
            search_url(1, " love "),
            "https://rawbaka.site/?s=love&post_type=manga"
        );
        assert_eq!(
            search_url(2, "love"),
            "https://rawbaka.site/page/2/?s=love&post_type=manga"
        );
    }

    #[test]
    fn query_values_encode_spaces_and_unicode() {
        assert_eq!(query_value("a b"), "a%20b");
        assert_eq!(query_value("ラブ"), "%E3%83%A9%E3%83%96");
    }

    #[test]
    fn tile_orders_come_from_the_fragment() {
        let url = "https://cdn.rawbaka.site/a.jpg#2,5,8,4,3,1,7,6,0";
        assert_eq!(
            tile_order(url).unwrap(),
            Some(vec![2, 5, 8, 4, 3, 1, 7, 6, 0])
        );
        assert_eq!(tile_order("https://cdn.rawbaka.site/a.jpg").unwrap(), None);
        assert!(tile_order("https://cdn.rawbaka.site/a.jpg#x").is_err());
    }
}
