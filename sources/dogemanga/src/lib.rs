#[cfg(target_arch = "wasm32")]
mod wasm;

use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use tokio::sync::{Mutex, mpsc::Sender};
use url::Url;

const BASE_URL: &str = "https://dogemanga.com";
const REFERER: &str = "https://dogemanga.com/";
const SEARCH_URL: &str = "https://dogemanga.com/_search";
const DOCUMENT_ACCEPT: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";
const IMAGE_ACCEPT: &str = "image/avif,image/webp,image/png,image/svg+xml,image/*,*/*;q=0.8";
const RATE_WINDOW: Duration = Duration::from_secs(1);
const QUERY_COMPONENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'!')
    .add(b'"')
    .add(b'#')
    .add(b'$')
    .add(b'%')
    .add(b'&')
    .add(b'\'')
    .add(b'(')
    .add(b')')
    .add(b'+')
    .add(b',')
    .add(b'/')
    .add(b':')
    .add(b';')
    .add(b'<')
    .add(b'=')
    .add(b'>')
    .add(b'?')
    .add(b'@')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}')
    .add(b'~');

#[derive(Deserialize)]
struct SearchCards {
    manga_cards: Vec<String>,
    next: Option<String>,
}

pub struct DogeManga {
    info: SourceInfo,
    net: Net,
    sent: Mutex<VecDeque<Instant>>,
    popular_cursors: Mutex<Vec<Option<String>>>,
    latest_cursors: Mutex<Vec<Option<String>>>,
}

impl DogeManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            info: SourceInfo {
                id: 5_682_212_339_981_773_078,
                name: "漫畫狗".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("漫畫狗 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            sent: Mutex::new(VecDeque::new()),
            popular_cursors: Mutex::new(Vec::new()),
            latest_cursors: Mutex::new(Vec::new()),
        }
    }

    async fn get(&self, url: &str, accept: &str) -> Result<Response, SourceError> {
        if matches!(self.net, Net::Host(_)) {
            self.wait_for_request_slot().await;
        }
        self.net
            .send(
                Request::get(url)
                    .header("Referer", REFERER)
                    .header("Accept", accept),
            )
            .await?
            .success()
    }

    async fn wait_for_request_slot(&self) {
        let mut sent = self.sent.lock().await;
        loop {
            let now = Instant::now();
            sent.retain(|time| now.duration_since(*time) < RATE_WINDOW);
            if sent.len() < 5 {
                sent.push_back(now);
                return;
            }
            if let Some(first) = sent.front() {
                let delay = RATE_WINDOW.saturating_sub(now.duration_since(*first));
                #[cfg(target_arch = "wasm32")]
                std::thread::sleep(delay);
                #[cfg(not(target_arch = "wasm32"))]
                tokio::time::sleep(delay).await;
            }
        }
    }

    async fn get_cards(&self, url: &str) -> Result<SearchCards, SourceError> {
        let response = self.get(url, "*/*").await?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    #[expect(
        clippy::significant_drop_tightening,
        reason = "Keep the cursor lock across all iterations of a paginated request"
    )]
    async fn browse(
        &self,
        page: i32,
        first_url: &str,
        cursors: &Mutex<Vec<Option<String>>>,
    ) -> Result<MangasPage, SourceError> {
        let page = usize::try_from(page)
            .ok()
            .filter(|page| *page > 0)
            .ok_or_else(|| SourceError::Other("invalid page".to_owned()))?;
        let mut cursors = cursors.lock().await;
        let mut current = page.min(cursors.len() + 1);
        loop {
            let url = if current == 1 {
                first_url
            } else {
                cursors
                    .get(current - 2)
                    .and_then(Option::as_deref)
                    .ok_or_else(|| SourceError::Other("missing next page URL".to_owned()))?
            };
            let cards = self.get_cards(url).await?;
            cursors.truncate(current - 1);
            if current == page {
                let result = parse_cards(&cards);
                cursors.push(cards.next);
                drop(cursors);
                return result;
            }
            cursors.push(cards.next);
            current += 1;
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.get(url, DOCUMENT_ACCEPT).await?;
        let doc = Html::parse_document(&response.text());
        let base = document_base(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn manga_doc(&self, id: &str) -> Result<(Html, Url), SourceError> {
        self.get_doc(&format!("{BASE_URL}/m/{id}?l=en")).await
    }
}

#[async_trait]
impl Source for DogeManga {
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
        Err(SourceError::Unsupported)
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, SEARCH_URL, &self.popular_cursors).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, &format!("{SEARCH_URL}?s=1"), &self.latest_cursors)
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let mut mangas = Vec::new();
            if let Some(id) = manga_id(&url, &parse_url(BASE_URL)?) {
                let (doc, base) = self.manga_doc(&id).await?;
                mangas.push(parse_details(&doc, &base, &id)?);
            }
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        parse_cards(&self.get_cards(&search_url(query, page)).await?)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(SourceError::Other(
                "getMangaUpdate called with nothing to fetch (fetchDetails=false, fetchChapters=false)"
                    .to_owned(),
            ));
        }
        let (doc, base) = self.manga_doc(&manga.url).await?;
        let mut details = parse_details(&doc, &base, &manga.url)?;
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: parse_chapters(&doc, &base)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}/m/{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&chapter_url(chapter)).await?;
        let images = selector("img.site-reader__image[data-page-image-url]")?;
        Ok(doc
            .select(&images)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "data-page-image-url")),
                music_key: None,
            })
            .collect())
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page.image_url.as_deref().ok_or(SourceError::Unsupported)?;
        let fetched = self.fetch_thumbnail(url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url, IMAGE_ACCEPT).await?.into_fetched())
    }
}

fn chapter_url(chapter: &SChapter) -> String {
    format!("{BASE_URL}/p/{}", chapter.url)
}

fn search_url(query: &str, page: i32) -> String {
    let query = utf8_percent_encode(query.trim(), QUERY_COMPONENT);
    if page > 1 {
        let offset = (page - 1).wrapping_mul(24);
        format!("{SEARCH_URL}?q={query}&o={offset}")
    } else {
        format!("{SEARCH_URL}?q={query}")
    }
}

fn manga_id(url: &Url, base: &Url) -> Option<String> {
    if url.host_str() != base.host_str() {
        return None;
    }
    let mut parts = url.path_segments()?.map(decode_segment);
    if parts.next()?.as_ref() != "m" {
        return None;
    }
    parts
        .next()
        .filter(|id| !id.is_empty())
        .map(std::borrow::Cow::into_owned)
}

fn decode_segment(segment: &str) -> std::borrow::Cow<'_, str> {
    percent_decode_str(segment).decode_utf8_lossy()
}

fn parse_cards(cards: &SearchCards) -> Result<MangasPage, SourceError> {
    let doc = Html::parse_fragment(&cards.manga_cards.concat());
    let base = document_base(&doc, BASE_URL)?;
    let card_selector = selector(".site-card[data-manga-id]")?;
    let title = selector(".site-card__manga-title")?;
    let image = selector("img.card-img-top")?;
    let mangas = doc
        .select(&card_selector)
        .filter_map(|card| {
            let mut manga = new_manga(
                card.attr("data-manga-id")?,
                text(card.select(&title).next()?),
            );
            manga.thumbnail_url = card
                .select(&image)
                .next()
                .map(|img| abs_url(&base, img, "src"));
            Some(manga)
        })
        .collect();
    Ok(MangasPage {
        mangas,
        has_next_page: cards.next.is_some(),
    })
}

fn parse_details(doc: &Html, base: &Url, id: &str) -> Result<SManga, SourceError> {
    let card = doc
        .select(&selector(".site-main-content > .site-card")?)
        .next()
        .ok_or_else(|| missing("manga card"))?;
    let title = card
        .select(&selector(".site-card__manga-title")?)
        .next()
        .ok_or_else(|| missing("manga title"))?;
    let mut manga = new_manga(id, text(title));
    let author = card
        .select(&selector("h4 a")?)
        .map(text)
        .collect::<Vec<_>>()
        .join(", ");
    manga.author = (!author.is_empty()).then_some(author);
    manga.description = card
        .select(&selector(".site-card__brief")?)
        .next()
        .map(text);
    manga.thumbnail_url = card
        .select(&selector("img.site-manga__cover-image")?)
        .next()
        .map(|img| abs_url(base, img, "src"));
    let info = card.select(&selector("small")?).next().map_or_default(text);
    manga.status = if info.contains("status: Ongoing") {
        1
    } else if info.contains("status: Finished") {
        2
    } else {
        0
    };
    Ok(manga)
}

fn new_manga(id: &str, title: String) -> SManga {
    SManga {
        url: id.to_owned(),
        title: Some(title),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        thumbnail_url: None,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: serde_json::Map::new(),
        ..Default::default()
    }
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let links = selector("#site-manga__tab-pane-all .site-manga-thumbnail__link")?;
    let names = selector("span.text-center")?;
    doc.select(&links)
        .map(|link| {
            let href = parse_url(&abs_url(base, link, "href"))?;
            let id = href
                .path_segments()
                .and_then(Iterator::last)
                .ok_or_else(|| missing("chapter ID"))?;
            let name = link
                .select(&names)
                .next()
                .ok_or_else(|| missing("chapter name"))?;
            Ok(SChapter {
                url: decode_segment(id).into_owned(),
                name: text(name),
                chapter_number: -1.0,
                date_upload: 0,
                scanlator: None,
                memo: serde_json::Map::new(),
                ..Default::default()
            })
        })
        .collect()
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|error| SourceError::Other(error.to_string()))
}

fn missing(field: &str) -> SourceError {
    SourceError::Other(format!("missing {field}"))
}

fn parse_url(raw: &str) -> Result<Url, SourceError> {
    Url::parse(raw).map_err(|error| SourceError::Other(error.to_string()))
}

fn document_base(doc: &Html, url: &str) -> Result<Url, SourceError> {
    let base = parse_url(url)?;
    Ok(doc
        .select(&selector("base[href]")?)
        .find_map(|el| join_attribute(&base, el, "href"))
        .unwrap_or(base))
}

fn join_attribute(base: &Url, el: ElementRef<'_>, attr: &str) -> Option<Url> {
    let value = el.attr(attr)?.trim();
    if value.is_empty() {
        return None;
    }
    base.join(value).ok()
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    join_attribute(base, el, attr).map_or_default(Into::into)
}

fn text(el: ElementRef<'_>) -> String {
    el.descendants()
        .filter_map(|node| match node.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(el) if el.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect::<String>()
        .split([' ', '\t', '\n', '\r', '\u{c}', '\u{a0}'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_uses_okhttp_query_encoding_and_offset() {
        assert_eq!(
            search_url("  茶 & coffee+  ", 3),
            format!("{SEARCH_URL}?q=%E8%8C%B6%20%26%20coffee%2B&o=48"),
        );
        assert_eq!(search_url("", 1), format!("{SEARCH_URL}?q="));
    }

    #[test]
    fn manga_links_decode_only_the_id_segment() {
        let base = Url::parse(BASE_URL).unwrap();
        let url = base.join("/m/a%2Fb/extra?l=en").unwrap();
        assert_eq!(manga_id(&url, &base).as_deref(), Some("a/b"));
        assert_eq!(manga_id(&base.join("/m/").unwrap(), &base), None);
        assert_eq!(
            manga_id(&Url::parse("https://example.net/m/a").unwrap(), &base),
            None
        );
    }
}
