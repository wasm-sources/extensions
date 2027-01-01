mod descramble;
mod dto;
mod html;
mod seed_random;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use dto::{ComicData, ComicPage, parse_chapter_date};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use scraper::Html;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, doc_base_url, elements_text, jsoup_text, parse_selector, strip_domain};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://novema.jp";
const SOURCE_ID: i64 = 218_928_749_727_744_731;
const SEED_PARAM: &str = "seed";
const SIZE_PARAM: &str = "size";
const JPEG_CONTENT_TYPE: &str = "image/jpeg";

pub struct Comicgrast {
    info: SourceInfo,
    net: Net,
}

impl Comicgrast {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Comic Grast".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Comic Grast ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn send_ok(&self, url: &str) -> Result<Response, SourceError> {
        self.net.send(Request::get(url)).await?.success()
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.send_ok(url).await?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_bytes(&self, url: &str) -> Result<Fetched, SourceError> {
        let response = self.send_ok(url).await?;
        let parsed = Url::parse(url).map_err(|error| SourceError::Other(error.to_string()))?;
        let seed = query_value(&parsed, SEED_PARAM);
        let size = query_value(&parsed, SIZE_PARAM);
        match (seed, size) {
            (Some(seed), Some(size)) => {
                let slices: f32 = size.parse().map_err(|error: std::num::ParseFloatError| {
                    SourceError::Other(error.to_string())
                })?;
                Ok(Fetched {
                    content_type: JPEG_CONTENT_TYPE.to_owned(),
                    body: descramble::unscramble(&response.body, slices, &seed)?,
                })
            }
            _ => Ok(response.into_fetched()),
        }
    }

    async fn search_page(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_document(url).await?;
        parse_manga_list(&doc, &base)
    }
}

fn query_value(url: &Url, name: &str) -> Option<String> {
    url.query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
        .filter(|value| !value.is_empty())
}

fn search_url(page: i32, query: &str) -> Result<String, SourceError> {
    let mut url = Url::parse(&format!("{BASE_URL}/comic/search/{page}"))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    url.query_pairs_mut()
        .append_pair("type", "0")
        .append_pair("word", query);
    Ok(url.as_str().replace('+', "%20"))
}

fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_sel = parse_selector("ul.comicList > li")?;
    let title_sel = parse_selector("dl > dt > p.line-clamp.n2")?;
    let link_sel = parse_selector("a")?;
    let img_sel = parse_selector("img")?;
    let mut mangas = Vec::new();
    for item in doc.select(&item_sel) {
        let link = item
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("comic item without a link".to_owned()))?;
        let thumbnail_url = item
            .select(&img_sel)
            .next()
            .map(|img| abs_url(base, img, "data-src"));
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(elements_text(item.select(&title_sel))),
            thumbnail_url,
            author: None,
            artist: None,
            description: None,
            genre: None,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        });
    }
    let next_sel = parse_selector(".pageList li.next")?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

fn parse_details(doc: &Html, base: &Url, fallback: &SManga) -> Result<SManga, SourceError> {
    let title = doc
        .select(&parse_selector(".comicTit")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing comic title".to_owned()))?;
    let description = doc
        .select(&parse_selector(".comicStory .txtAcd_text_inner")?)
        .next()
        .map(jsoup_text);
    let authors: Vec<String> = doc
        .select(&parse_selector(".credit li")?)
        .map(jsoup_text)
        .collect();
    let genres: Vec<String> = doc
        .select(&parse_selector(".topCategoryTag ul li a")?)
        .map(|el| jsoup_text(el).trim_start_matches('#').to_owned())
        .collect();
    let thumbnail_url = match doc.select(&parse_selector(".serialMainImage")?).next() {
        Some(image) => Some(abs_url(base, image, "src")),
        None => fallback.thumbnail_url.clone(),
    };
    Ok(SManga {
        url: fallback.url.clone(),
        title: Some(title),
        thumbnail_url,
        author: Some(authors.join(", ")),
        artist: None,
        description,
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let article_sel = parse_selector(".comicSerialList article a")?;
    let name_sel = parse_selector(".storyTitle")?;
    let date_sel = parse_selector(".update")?;
    let mut chapters = Vec::new();
    for link in doc.select(&article_sel) {
        let absolute = abs_url(base, link, "href");
        if absolute.is_empty() {
            continue;
        }
        let date_text = elements_text(link.select(&date_sel)).replace(" 更新", "");
        chapters.push(SChapter {
            url: strip_domain(&absolute),
            name: elements_text(link.select(&name_sel)),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: parse_chapter_date(&date_text),
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn comic_data(doc: &Html) -> Result<ComicData, SourceError> {
    let script = doc
        .select(&parse_selector("#comic-data")?)
        .next()
        .ok_or_else(|| SourceError::Other("Comic data not found".to_owned()))?;
    let raw: String = script.text().collect();
    serde_json::from_str(&raw).map_err(|error| SourceError::Other(error.to_string()))
}

fn page_urls(content_url: &str, pages: &[ComicPage]) -> Result<Vec<String>, SourceError> {
    pages
        .iter()
        .map(|page| {
            let mut url = Url::parse(&format!("{content_url}/{}", page.name))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            url.query_pairs_mut()
                .append_pair(SEED_PARAM, &page.seed)
                .append_pair(SIZE_PARAM, &page.size.to_string());
            Ok(url.into())
        })
        .collect()
}

fn urls_of(manga: Option<&SManga>, chapters: &[SChapter]) -> (Option<String>, Vec<Option<String>>) {
    let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
    let chapter_urls = chapters
        .iter()
        .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
        .collect();
    (manga_url, chapter_urls)
}

#[async_trait]
impl Source for Comicgrast {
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
        self.search_page(&format!("{BASE_URL}/comic/serial/{page}"))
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
        self.search_page(&search_url(page, query)?).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self
            .get_document(&format!("{BASE_URL}{}", manga.url))
            .await?;
        let details = parse_details(&doc, &base, &manga)?;
        let chapters = parse_chapters(&doc, &base)?;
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
        Ok(urls_of(manga, chapters))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let comic = {
            let (doc, _) = self
                .get_document(&format!("{BASE_URL}{}", chapter.url))
                .await?;
            comic_data(&doc)?
        };
        let content_url = format!(
            "{BASE_URL}/img/serial-comic/{}/{}/content",
            comic.serial_comic_id, comic.story_number
        );
        let index: Vec<ComicPage> = serde_json::from_slice(
            &self
                .send_ok(&format!("{content_url}/index.json"))
                .await?
                .body,
        )
        .map_err(|error| SourceError::Other(error.to_string()))?;
        let urls = page_urls(&content_url, &index)?;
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
        let fetched = self.fetch_bytes(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_bytes(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_urls_keep_the_raw_word_and_type() {
        let url = search_url(2, "a b").expect("url");
        assert_eq!(url, "https://novema.jp/comic/search/2?type=0&word=a%20b");
    }

    #[test]
    fn page_urls_carry_seed_and_size() {
        let pages = vec![ComicPage {
            name: "001.jpg".to_owned(),
            seed: "s".to_owned(),
            size: 4,
        }];
        let urls = page_urls("https://novema.jp/c", &pages).expect("urls");
        assert_eq!(
            urls,
            vec!["https://novema.jp/c/001.jpg?seed=s&size=4".to_owned()]
        );
    }
}
