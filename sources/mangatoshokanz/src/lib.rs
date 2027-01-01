#[cfg(target_arch = "wasm32")]
mod wasm;

mod descramble;
mod html;
mod viewer;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::descramble::{descramble_jpeg, parse_descriptor};
use crate::html::{child_text, first_text, own_text, selector, text};
use crate::viewer::decode_document;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.mangaz.com";
const VIEWER_HOST: &str = "vw.mangaz.com";
const R18_HOST: &str = "r18.mangaz.com";
const SOURCE_ID: i64 = 7_564_150_377_964_448_106;

const CATEGORIES: &[&str] = &["All", "Mens", "Womens", "TL", "BL", "R18"];
const SORTS: &[&str] = &["Popular", "New"];

pub struct MangaToshokanZ {
    info: SourceInfo,
    net: Net,
    r18_unlocked: std::sync::Mutex<bool>,
}

impl MangaToshokanZ {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "マンガ図書館Z".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("マンガ図書館Z ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            r18_unlocked: std::sync::Mutex::new(false),
        }
    }

    async fn unlock_r18(&self) {
        let needed = self.r18_unlocked.lock().is_ok_and(|unlocked| !*unlocked);
        if !needed {
            return;
        }
        if let Ok(mut unlocked) = self.r18_unlocked.lock() {
            *unlocked = true;
        }
        let request = Request {
            method: "HEAD".to_owned(),
            url: format!("https://{R18_HOST}/attention/r18/yes"),
            headers: vec![("cookie".to_owned(), "_LANG_=ja".to_owned())],
            body: None,
        };
        let _response = self.net.send(request).await;
    }

    async fn send(&self, request: Request) -> Result<ext_common::Response, SourceError> {
        if request.url.contains(R18_HOST) {
            self.unlock_r18().await;
        }
        let mut request = request.header("cookie", "_LANG_=ja");
        if request.url.contains("addpage_renewal") {
            request = request.header("X-Requested-With", "XMLHttpRequest");
        }
        self.net.send(request).await
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = base_of(&doc, &response.url)?;
        Ok((doc, base))
    }

    fn manga_url(manga: &SManga) -> Result<String, SourceError> {
        let thumbnail = manga
            .thumbnail_url
            .as_deref()
            .ok_or_else(|| SourceError::Other("missing thumbnail".to_owned()))?;
        let book_id = thumbnail
            .rsplit_once('/')
            .map_or(thumbnail, |(rest, _)| rest)
            .rsplit_once('/')
            .map_or(thumbnail, |(_, id)| id);
        Ok(format!("{BASE_URL}/book/detail/{book_id}"))
    }

    fn chapter_list_url(manga: &SManga) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/series/detail"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("invalid url".to_owned()))?;
            segments.push(&manga.url);
        }
        Ok(url.to_string())
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("https://{VIEWER_HOST}/virgo/view/{}", chapter.url)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn base_of(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Some(base) = selector("base[href]")
        .and_then(|sel| doc.select(&sel).next())
        .and_then(|el| el.attr("href").map(str::trim))
        .filter(|href| !href.is_empty())
        && let Ok(joined) = parsed.join(base)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn mangas_from(doc: &Html, css: &str) -> Result<Vec<SManga>, SourceError> {
    let items = selector(css).ok_or_else(|| SourceError::Other("invalid selector".to_owned()))?;
    let links =
        selector("a[href*=\"/detail/\"]").ok_or_else(|| SourceError::Other("bad".to_owned()))?;
    let titles = selector("h2, span.trim").ok_or_else(|| SourceError::Other("bad".to_owned()))?;
    let images = selector("img").ok_or_else(|| SourceError::Other("bad".to_owned()))?;
    let consent = selector(".iconConsent").ok_or_else(|| SourceError::Other("bad".to_owned()))?;
    let mut mangas = Vec::new();
    for item in doc.select(&items) {
        if item.select(&consent).next().is_some() {
            continue;
        }
        let link = item
            .select(&links)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
        let title = item
            .select(&titles)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let image = item
            .select(&images)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga image".to_owned()))?;
        let thumbnail = image
            .attr("data-src")
            .map(str::to_owned)
            .filter(|value| !value.is_empty())
            .or_else(|| image.attr("src").map(str::to_owned));
        mangas.push(SManga {
            url: tail(link.attr("href").unwrap_or_default()),
            title: Some(text(title)),
            thumbnail_url: thumbnail,
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn tail(raw: &str) -> String {
    raw.rsplit_once('/').map_or(raw, |(_, id)| id).to_owned()
}

fn page_of(doc: &Html) -> Result<MangasPage, SourceError> {
    let mangas = mangas_from(doc, "body > li")?;
    let has_next_page = mangas.len() == 50;
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn parse_details(doc: &Html, manga: &SManga) -> Result<SManga, SourceError> {
    let credit = selector("span.bookinfoDetailAuthor")
        .ok_or_else(|| SourceError::Other("invalid selector".to_owned()))?;
    let anchors = selector("a").ok_or_else(|| SourceError::Other("invalid selector".to_owned()))?;
    let credits: Vec<ElementRef> = doc
        .select(&credit)
        .filter(|span| span.select(&anchors).next().is_some())
        .collect();
    let (artists, authors): (Vec<ElementRef>, Vec<ElementRef>) =
        credits.into_iter().partition(|span| {
            let label = own_text(*span);
            label.contains('画') || label.contains("マンガ")
        });
    let names = |spans: &[ElementRef]| -> Result<Option<String>, SourceError> {
        let mut values = Vec::new();
        for span in spans {
            let link = span
                .select(&anchors)
                .next()
                .ok_or_else(|| SourceError::Other("missing creator".to_owned()))?;
            values.push(text(link));
        }
        Ok((!values.is_empty()).then(|| values.join(", ")))
    };

    Ok(SManga {
        url: manga.url.clone(),
        title: manga.title.clone(),
        thumbnail_url: manga.thumbnail_url.clone(),
        author: names(&authors)?,
        artist: names(&artists)?,
        description: first_text(doc, ".wordbreak"),
        genre: {
            let tags = selector("#tags li.tag a")
                .ok_or_else(|| SourceError::Other("invalid selector".to_owned()))?;
            let values: Vec<String> = doc.select(&tags).map(text).collect();
            (!values.is_empty()).then(|| values.join(", "))
        },
        status: 0,
        initialized: true,
        ..SManga::default()
    })
}

async fn chapter_list(
    source: &MangaToshokanZ,
    manga: &SManga,
) -> Result<Vec<SChapter>, SourceError> {
    let response = source
        .send(Request::get(MangaToshokanZ::chapter_list_url(manga)?))
        .await?
        .success()?;
    let doc = Html::parse_document(&response.text());
    let is_book = Url::parse(&response.url)
        .ok()
        .and_then(|url| {
            url.path_segments()
                .and_then(|mut segments| segments.next())
                .map(str::to_owned)
        })
        .is_some_and(|segment| segment == "book");
    let base = base_of(&doc, &response.url)?;
    if is_book {
        let name = first_text(&doc, ".GA4_booktitle")
            .ok_or_else(|| SourceError::Other("missing chapter title".to_owned()))?;
        return Ok(vec![SChapter {
            name,
            url: tail(base.as_str()),
            chapter_number: 1.0,
            date_upload: 0,
            ..SChapter::default()
        }]);
    }
    let items = selector(".itemList li")
        .ok_or_else(|| SourceError::Other("invalid selector".to_owned()))?;
    let mut ordered: Vec<ElementRef> = doc.select(&items).collect();
    ordered.reverse();
    let mut chapters = Vec::new();
    for (index, item) in ordered.iter().enumerate() {
        let name = child_text(*item, ".title")
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        let link =
            selector("a").ok_or_else(|| SourceError::Other("invalid selector".to_owned()))?;
        let href = item
            .select(&link)
            .next()
            .and_then(|link| link.attr("href"))
            .ok_or_else(|| SourceError::Other("missing chapter link".to_owned()))?;
        chapters.push(SChapter {
            name,
            url: tail(href),
            chapter_number: f32::from(u16::try_from(index).unwrap_or(u16::MAX)),
            date_upload: 0,
            ..SChapter::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

#[async_trait]
impl Source for MangaToshokanZ {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Category".to_owned(),
                values: CATEGORIES.iter().map(|value| (*value).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Sort".to_owned(),
                values: SORTS.iter().map(|value| (*value).to_owned()).collect(),
                default: 0,
            },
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, _) = self.get_doc(format!("{BASE_URL}/ranking/views")).await?;
        Ok(MangasPage {
            mangas: mangas_from(&doc, "ul.rankingListThum > li")?,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/title/addpage_renewal?type=official&sort=new&page={page}");
        let (doc, _) = self.get_doc(url).await?;
        page_of(&doc)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut category = 0usize;
        let mut sort = 0usize;
        for change in filters {
            match change.position {
                0 => {
                    if let Some(state) = change
                        .select_state
                        .and_then(|value| usize::try_from(value).ok())
                    {
                        category = state.min(CATEGORIES.len().saturating_sub(1));
                    }
                }
                1 => {
                    if let Some(state) = change
                        .select_state
                        .and_then(|value| usize::try_from(value).ok())
                    {
                        sort = state.min(SORTS.len().saturating_sub(1));
                    }
                }
                _ => {}
            }
        }
        let host = if category == 5 {
            R18_HOST
        } else {
            "www.mangaz.com"
        };
        let mut url = format!(
            "https://{host}/title/addpage_renewal?query={}&page={page}",
            encode_query_component(query)
        );
        if category != 0 {
            let _formatted = write!(
                url,
                "&category={}",
                CATEGORIES
                    .get(category)
                    .ok_or_else(|| SourceError::Other("invalid CATEGORIES index".to_owned()))?
                    .to_lowercase()
            );
        }
        {
            let _formatted = write!(
                url,
                "&sort={}",
                SORTS
                    .get(sort)
                    .ok_or_else(|| SourceError::Other("invalid SORTS index".to_owned()))?
                    .to_lowercase()
            );
        }
        let (doc, _) = self.get_doc(url).await?;
        page_of(&doc)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = if fetch_details {
            let (doc, _) = self.get_doc(Self::manga_url(&manga)?).await?;
            parse_details(&doc, &manga)?
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            chapter_list(self, &details).await?
        } else {
            chapters
        };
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
        let manga_url = manga.map(Self::manga_url).transpose()?;
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, _) = self.get_doc(Self::chapter_url(chapter)).await?;
        let encoded = first_text(&doc, "#doc")
            .ok_or_else(|| SourceError::Other("missing viewer document".to_owned()))?;
        let viewer = decode_document(&encoded)
            .ok_or_else(|| SourceError::Other("invalid viewer document".to_owned()))?;
        let dir = format!("{}{}", viewer.location.base, viewer.location.scramble_dir);
        let mut orders = viewer.orders;
        orders.sort_by_key(|order| order.no);
        Ok(orders
            .iter()
            .enumerate()
            .map(|(index, order)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{dir}/{}#{}", order.name, order.scramble.encode())),
                music_key: None,
            })
            .collect())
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let (clean, fragment) = match url.split_once('#') {
            Some((clean, fragment)) => (clean.to_owned(), Some(fragment.to_owned())),
            None => (url.clone(), None),
        };
        let response = self.send(Request::get(clean)).await?.success()?;
        let fetched = match fragment.as_deref().and_then(parse_descriptor) {
            Some(descriptor) => Fetched {
                content_type: "image/jpeg".to_owned(),
                body: descramble_jpeg(&response.body, &descriptor)?,
            },
            None => response.into_fetched(),
        };
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn encode_query_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for &byte in raw.as_bytes() {
        let keep = matches!(
            byte,
            b'A'..=b'Z'
                | b'a'..=b'z'
                | b'0'..=b'9'
                | b'-'
                | b'.'
                | b'_'
                | b'~'
                | b'!'
                | b'$'
                | b'('
                | b')'
                | b'*'
                | b'+'
                | b','
                | b';'
                | b':'
                | b'@'
                | b'/'
                | b'?'
                | b'['
                | b']'
                | b'{'
                | b'}'
                | b'|'
                | b'\\'
                | b'^'
                | b'`'
        );
        if keep {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn book_ids_come_from_the_thumbnail() {
        let manga = SManga {
            thumbnail_url: Some(
                "https://mangaz-books.j-comi.jp/Books/41/41511/cover1716282888.webp".to_owned(),
            ),
            ..SManga::default()
        };
        assert_eq!(
            MangaToshokanZ::manga_url(&manga).unwrap(),
            "https://www.mangaz.com/book/detail/41511"
        );
    }

    #[test]
    fn series_urls_keep_the_path_segment_escaped() {
        let manga = SManga {
            url: "/zzzz-missing".to_owned(),
            ..SManga::default()
        };
        assert_eq!(
            MangaToshokanZ::chapter_list_url(&manga).unwrap(),
            "https://www.mangaz.com/series/detail/%2Fzzzz-missing"
        );
    }

    #[test]
    fn query_components_are_encoded() {
        assert_eq!(encode_query_component("love"), "love");
        assert_eq!(encode_query_component("a b"), "a%20b");
    }
}
