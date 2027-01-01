mod date;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use percent_encoding::percent_decode_str;
use scraper::{Element, ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const HOST: &str = "furyosociety.com";
const BASE: &str = "https://www.furyosociety.com";
const REFERER: &str = "https://www.furyosociety.com/";

pub struct FuryoSquad {
    info: SourceInfo,
    net: Net,
    now: Clock,
    last_dispatch: Mutex<Option<Instant>>,
}

impl FuryoSquad {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 267_710_359_229_814_456,
                name: "FuryoSquad".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("FuryoSquad ({})", lang.to_uppercase()),
                base_url: Some(BASE.to_owned()),
                home_url: Some(BASE.to_owned()),
            },
            net,
            now,
            last_dispatch: Mutex::new(None),
        }
    }

    fn take_slot(&self) -> Result<Option<Duration>, SourceError> {
        let mut last = self.last_dispatch.lock().map_err(other)?;
        let now = Instant::now();
        let wait = last.map_or(Duration::ZERO, |last| {
            Duration::from_secs(1).saturating_sub(now.duration_since(last))
        });
        if wait.is_zero() {
            *last = Some(now);
            drop(last);
            Ok(None)
        } else {
            Ok(Some(wait))
        }
    }

    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        if matches!(&self.net, Net::Host(_)) {
            while let Some(wait) = self.take_slot()? {
                #[cfg(target_arch = "wasm32")]
                std::thread::sleep(wait);
                #[cfg(not(target_arch = "wasm32"))]
                tokio::time::sleep(wait).await;
            }
        }
        self.net
            .send(request.header("Referer", REFERER))
            .await?
            .success()
    }

    async fn document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let url = Url::parse(url).map_err(other)?;
        let response = self
            .send(
                Request::get(url.as_str())
                    .header("Cache-Control", "max-age=600")
                    .header(
                        "Accept",
                        "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
                    ),
            )
            .await?;
        let document = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(other)?;
        let base = document
            .select(&selector("base[href]")?)
            .next()
            .and_then(|el| el.attr("href"))
            .and_then(|href| base.join(href).ok())
            .unwrap_or(base);
        Ok((document, base))
    }

    async fn update(&self, mut manga: SManga) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.document(&site_url(&manga.url)).await?;
        update_details(&mut manga, &doc, &base)?;
        let chapters = parse_chapters(&doc, (self.now)())?;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn image(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .send(Request::get(url).header(
                "Accept",
                "image/avif,image/webp,image/apng,image/*,*/*;q=0.8",
            ))
            .await?
            .into_fetched())
    }
}

#[async_trait]
impl Source for FuryoSquad {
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
        let (doc, base) = self.document(&site_url("/mangas")).await?;
        let title = selector("span.fs-comic-title a")?;
        let link = selector("div.fs-card-img-container a")?;
        let image = selector("div.fs-card-img-container img")?;
        let mangas = doc
            .select(&selector("div#fs-tous div.fs-card-body")?)
            .filter_map(|el| {
                let title = el.select(&title).next()?;
                let link = el.select(&link).next()?;
                Some(list_entry(title, link, el.select(&image).next(), &base))
            })
            .collect();
        Ok(listing(mangas))
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.document(REFERER).await?;
        let title = selector("span.fs-comic-title a")?;
        let image = selector("img.fs-chap-img")?;
        let mut seen = HashSet::new();
        let mangas = doc
            .select(&selector("table.table-striped tr")?)
            .filter_map(|el| {
                let title = el.select(&title).next()?;
                let manga = list_entry(title, title, el.select(&image).next(), &base);
                seen.insert(manga.url.clone()).then_some(manga)
            })
            .collect();
        Ok(listing(mangas))
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = http_url(query) {
            let mut mangas = Vec::new();
            if let Some(path) = series_path(&url) {
                mangas.push(
                    self.update(SManga {
                        url: path,
                        ..SManga::default()
                    })
                    .await?
                    .manga,
                );
            }
            return Ok(listing(mangas));
        }
        let query = query.to_lowercase();
        let mut page = self.popular(1).await?;
        page.mangas.retain(|manga| {
            manga
                .title
                .as_deref()
                .is_some_and(|title| title.to_lowercase().contains(&query))
        });
        Ok(page)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(other(
                "java.lang.IllegalStateException: getMangaUpdate called with nothing to fetch (fetchDetails=false, fetchChapters=false)",
            ));
        }
        let mut update = self.update(manga).await?;
        update.manga.initialized = true;
        Ok(update)
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| site_url(&manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(site_url(&chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.document(&site_url(&chapter.url)).await?;
        Ok(doc
            .select(&selector("div.fs-read img[id]")?)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url(&base, image)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| other("java.lang.Exception: getImageUrl not implemented"))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self.image(&self.image_url(page).await?).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.image(url).await
    }
}

fn listing(mangas: Vec<SManga>) -> MangasPage {
    MangasPage {
        mangas,
        has_next_page: false,
    }
}

fn list_entry(
    title: ElementRef<'_>,
    link: ElementRef<'_>,
    image: Option<ElementRef<'_>>,
    base: &Url,
) -> SManga {
    SManga {
        url: encoded_path(link.attr("href").unwrap_or_default()),
        title: Some(text(title)),
        thumbnail_url: image.map(|el| image_url(base, el)),
        ..SManga::default()
    }
}

fn update_details(manga: &mut SManga, doc: &Html, base: &Url) -> Result<(), SourceError> {
    if let Some(title) = doc.select(&selector("h1.fs-comic-title")?).next() {
        manga.title = Some(text(title));
    }
    if let Some(info) = doc.select(&selector("div.comic-info")?).next() {
        for label in info.select(&selector("p.fs-comic-label")?) {
            let value = label.next_sibling_element().map(text);
            match text(label).to_lowercase().as_str() {
                "scénario" => manga.author = value,
                "dessins" => manga.artist = value,
                "genre" => manga.genre = value,
                _ => {}
            }
        }
        manga.description = info
            .select(&selector("div.fs-comic-description")?)
            .next()
            .map(text);
        manga.thumbnail_url = info
            .select(&selector("img.comic-cover")?)
            .next()
            .map(|el| image_url(base, el));
    }
    Ok(())
}

fn parse_chapters(doc: &Html, now: i64) -> Result<Vec<SChapter>, SourceError> {
    let link = selector("div.title a")?;
    let date = selector("div.meta_r")?;
    doc.select(&selector("div.fs-chapter-list div.element")?)
        .map(|el| {
            let anchor = el
                .select(&link)
                .next()
                .ok_or_else(|| other("java.lang.NullPointerException: null"))?;
            let date_text = el.select(&date).next().map_or_else(String::new, text);
            Ok(SChapter {
                url: encoded_path(anchor.attr("href").unwrap_or_default()),
                name: anchor.attr("title").unwrap_or_default().to_owned(),
                date_upload: date::parse(&date_text, now),
                chapter_number: -1.0,
                ..SChapter::default()
            })
        })
        .collect()
}

fn other(message: impl std::fmt::Display) -> SourceError {
    SourceError::Other(message.to_string())
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(other)
}

fn text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    append_text(element, &mut raw);
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn append_text(element: ElementRef<'_>, raw: &mut String) {
    for node in element.children() {
        match node.value() {
            Node::Text(text) => raw.push_str(text),
            Node::Element(tag) if !matches!(tag.name(), "script" | "style") => {
                let block = matches!(
                    tag.name(),
                    "br" | "div"
                        | "p"
                        | "li"
                        | "ul"
                        | "ol"
                        | "blockquote"
                        | "h1"
                        | "h2"
                        | "h3"
                        | "h4"
                        | "h5"
                        | "h6"
                        | "hr"
                        | "section"
                        | "table"
                        | "tr"
                        | "td"
                );
                if block {
                    raw.push(' ');
                }
                if let Some(child) = ElementRef::wrap(node) {
                    append_text(child, raw);
                }
                if block {
                    raw.push(' ');
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

fn image_url(base: &Url, image: ElementRef<'_>) -> String {
    image
        .attr("src")
        .and_then(|src| base.join(src).ok())
        .map_or_else(String::new, Into::into)
}

fn site_url(path: &str) -> String {
    format!("{BASE}{path}")
}

fn http_url(raw: &str) -> Option<Url> {
    Url::parse(raw)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

fn encoded_path(raw: &str) -> String {
    http_url(raw).map_or_else(|| raw.to_owned(), |url| url.path().to_owned())
}

fn series_path(url: &Url) -> Option<String> {
    if !url.host_str()?.contains(HOST) {
        return None;
    }
    let segments: Vec<_> = url
        .path_segments()?
        .map(|segment| percent_decode_str(segment).decode_utf8_lossy())
        .collect();
    if segments.iter().any(|segment| segment == "series") {
        return Some(url.path().to_owned());
    }
    let read = segments.iter().position(|segment| segment == "read")?;
    Some(format!("/series/{}/", segments.get(read + 1)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_series_and_reader_links() {
        let series = Url::parse("https://furyosociety.com/series/a%20b/?q=1").unwrap();
        let reader = Url::parse("https://furyosociety.com/read/a%20b/fr/1/").unwrap();
        assert_eq!(series_path(&series).as_deref(), Some("/series/a%20b/"));
        assert_eq!(series_path(&reader).as_deref(), Some("/series/a b/"));
        assert_eq!(encoded_path(series.as_str()), "/series/a%20b/");
        assert_eq!(encoded_path("/series/a/?q=1"), "/series/a/?q=1");
    }
}
