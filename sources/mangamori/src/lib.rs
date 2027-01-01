mod dto;
mod nextjs;
mod scramble;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{Element, ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterPayload, ReaderPage, ReaderPayload, SearchComic, SearchResponse};
use crate::nextjs::{extract_next_js, has_fields};
use crate::scramble::{decode_map, unscramble};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangamori.dev";
const PREF_BASE_URL: &str = "overrideBaseUrl";
const PREF_TITLE: &str = "Tên miền tự chọn";
const PREF_DIALOG_MESSAGE: &str = "Bỏ trống để sử dụng giá trị mặc định";
const FRAGMENT_PREFIX: &str = "mm:";
const DETAIL_STATUSES: [&str; 2] = ["đang tiến hành", "hoàn thành"];

pub struct MangaMori {
    info: SourceInfo,
    net: Net,
    base: Mutex<Option<String>>,
}

impl MangaMori {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 5_806_092_734_120_749_569,
                name: "MangaMori".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("MangaMori ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            base: Mutex::new(None),
        }
    }

    fn base_url(&self) -> String {
        self.base
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
            .unwrap_or_else(|| BASE_URL.to_owned())
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((doc, base))
    }

    fn home_url(&self) -> String {
        Url::parse(&self.base_url()).map_or_else(|_| self.base_url(), |url| url.to_string())
    }

    fn search_url(&self, query: &str) -> String {
        let mut url = format!("{}/api/search?q=", self.base_url());
        for byte in query.bytes() {
            if byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'!' | b'\'' | b'(' | b')' | b'*' | b'-' | b'.' | b'_' | b'~'
                )
            {
                url.push(char::from(byte));
            } else {
                let _formatted = write!(url, "%{byte:02X}");
            }
        }
        url
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}/truyen/{}", self.base_url(), slug_of(&manga.url))
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}/truyen/{}", self.base_url(), chapter.url)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    pub async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base =
            Url::parse(&self.base_url()).map_err(|error| SourceError::Other(error.to_string()))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
        if segments.first() != Some(&"truyen") {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: (*slug).to_owned(),
            ..SManga::default()
        };
        let update = self.manga_update(manga, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
    }
}

fn slug_of(url: &str) -> &str {
    url.rsplit('/').next().unwrap_or(url)
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    append_text(element, &mut raw);
    raw.split([' ', '\t', '\n', '\r', '\u{c}', '\u{a0}'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            scraper::Node::Text(text) => Some(text.text.as_ref()),
            scraper::Node::Element(tag) if tag.name() == "br" => Some(" "),
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Element(_)
            | scraper::Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split([' ', '\t', '\n', '\r', '\u{c}', '\u{a0}'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn append_text(element: ElementRef<'_>, text: &mut String) {
    for node in element.children() {
        match node.value() {
            scraper::Node::Text(node) => text.push_str(&node.text),
            scraper::Node::Element(tag) if !matches!(tag.name(), "script" | "style") => {
                let block = tag.name() == "br";
                if block {
                    text.push(' ');
                }
                if let Some(child) = ElementRef::wrap(node) {
                    append_text(child, text);
                }
                if block {
                    text.push(' ');
                }
            }
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Element(_)
            | scraper::Node::ProcessingInstruction(_) => {}
        }
    }
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn listing_cards(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let cards = parse_selector("a.group.block.h-full[href^=\"/truyen/\"]")?;
    let titles = parse_selector("h3")?;
    let images = parse_selector("img")?;
    let mut mangas: Vec<SManga> = Vec::new();
    for card in doc.select(&cards) {
        let Some(title_element) = card.select(&titles).next() else {
            continue;
        };
        let href = card.attr("href").unwrap_or_default();
        let Some(slug) = href
            .split_once("/truyen/")
            .map(|(_, rest)| rest.split('/').next().unwrap_or_default())
            .filter(|slug| !slug.is_empty())
        else {
            continue;
        };
        if mangas.iter().any(|manga| manga.url == slug) {
            continue;
        }
        let author = title_element
            .next_sibling_element()
            .map(|sibling| jsoup_text(sibling))
            .filter(|author| !author.is_empty());
        mangas.push(SManga {
            url: slug.to_owned(),
            title: Some(jsoup_text(title_element)),
            thumbnail_url: card
                .select(&images)
                .next()
                .map(|image| abs_url(base, image, "src")),
            author,
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn status_of(container: ElementRef<'_>) -> Option<String> {
    let spans = Selector::parse("span").ok()?;
    container
        .select(&spans)
        .map(jsoup_text)
        .find(|text| DETAIL_STATUSES.contains(&text.to_lowercase().as_str()))
        .map(|text| text.to_lowercase())
}

fn description_of(doc: &Html) -> Result<Option<String>, SourceError> {
    for heading in doc.select(&parse_selector("h2")?) {
        if !own_text(heading).contains("Nội dung") {
            continue;
        }
        let Some(sibling) = heading.next_sibling_element() else {
            continue;
        };
        if sibling.value().name() == "p" {
            return Ok(Some(jsoup_text(sibling)));
        }
    }
    Ok(None)
}

fn stat(doc: &Html, icon: &str) -> Result<Option<String>, SourceError> {
    Ok(doc
        .select(&parse_selector(&format!(
            "span.inline-flex:has(svg.lucide-{icon}) span.font-semibold"
        ))?)
        .next()
        .map(jsoup_text))
}
fn parse_details(doc: &Html, base: &Url, slug: &str) -> Result<Option<SManga>, SourceError> {
    let Some(title_element) = doc.select(&parse_selector("h1")?).next() else {
        return Ok(None);
    };
    let container = title_element.parent().and_then(ElementRef::wrap);
    let status = container
        .and_then(status_of)
        .map_or(0, |text| match text.as_str() {
            "đang tiến hành" => 1,
            "hoàn thành" => 2,
            _ => 0,
        });
    let images = parse_selector("img")?;
    let thumbnail_url = container
        .and_then(|container| container.parent())
        .and_then(ElementRef::wrap)
        .and_then(|parent| parent.select(&images).next())
        .map(|image| abs_url(base, image, "src"));
    let author = title_element
        .next_sibling_element()
        .and_then(|sibling| {
            sibling
                .select(&parse_selector("span").ok()?)
                .map(jsoup_text)
                .collect::<Vec<_>>()
                .pop()
        })
        .filter(|author| !author.is_empty());
    Ok(Some(SManga {
        url: slug.to_owned(),
        title: Some(jsoup_text(title_element)),
        thumbnail_url,
        author,
        stats: ext_common::api::MangaStats {
            views: stat(doc, "eye")?.as_deref().and_then(parse_count),
            ..Default::default()
        },
        extra_info: [
            ("Số chương", stat(doc, "book-open")?),
            ("Cập nhật", stat(doc, "calendar")?),
        ]
        .into_iter()
        .filter_map(|(label, value)| {
            Some(ext_common::api::ExtraInfo {
                label: label.into(),
                value: value.filter(|v| !v.trim().is_empty())?,
            })
        })
        .collect(),
        description: description_of(doc)?,
        status,
        ..SManga::default()
    }))
}

fn chapter_payload(doc: &Html, slug: &str) -> Result<Option<Vec<SChapter>>, SourceError> {
    let Some(payload) = extract_next_js(doc, &has_fields(&["chapters", "rawChapters"])) else {
        return Ok(None);
    };
    let parsed: ChapterPayload = serde_json::from_value(payload)
        .map_err(|error| SourceError::Other(format!("invalid chapter payload: {error}")))?;
    Ok(Some(parsed.to_s_chapters(slug)))
}

#[must_use]
pub fn parse_instant(raw: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

fn fragment_parts(fragment: &str) -> Option<(u32, u32, Vec<u32>)> {
    let rest = fragment.strip_prefix(FRAGMENT_PREFIX)?;
    let mut parts = rest.splitn(3, ':');
    let rows = parts.next()?.parse::<u32>().ok()?;
    let cols = parts.next()?.parse::<u32>().ok()?;
    let map = parts
        .next()?
        .split(',')
        .map(str::parse::<u32>)
        .collect::<Result<Vec<u32>, _>>()
        .ok()?;
    Some((rows, cols, map))
}

fn image_request(image_url: &str) -> (String, Option<(u32, u32, Vec<u32>)>) {
    let Ok(mut url) = Url::parse(image_url) else {
        return (image_url.to_owned(), None);
    };
    let Some(fragment) = url.fragment().map(str::to_owned) else {
        return (image_url.to_owned(), None);
    };
    let parts = fragment_parts(&fragment);
    if parts.is_none() {
        return (image_url.to_owned(), None);
    }
    url.set_fragment(None);
    (url.to_string(), parts)
}

#[async_trait]
impl Source for MangaMori {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let current = self.base_url();
        Ok(vec![Preference::EditTextPreference {
            key: Some(PREF_BASE_URL.to_owned()),
            title: Some(PREF_TITLE.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(BASE_URL.to_owned()),
            dialog_title: Some(PREF_TITLE.to_owned()),
            dialog_message: Some(PREF_DIALOG_MESSAGE.to_owned()),
            text: None,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(text) = value
            && let Ok(mut guard) = self.base.lock()
        {
            *guard = Some(custom_base_url(&text));
        }
        self.preferences().await
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(self.home_url()).await?;
        Ok(MangasPage {
            mangas: listing_cards(&doc, &base)?,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: Vec::new(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if page > 1 || query.trim().is_empty() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let response = self
            .net
            .send(Request::get(self.search_url(query)))
            .await?
            .success()?;
        let result: SearchResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid search JSON: {error}")))?;
        Ok(MangasPage {
            mangas: result.data.iter().map(SearchComic::to_s_manga).collect(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = slug_of(&manga.url);
        let (doc, base) = self
            .get_doc(format!("{}/truyen/{slug}", self.base_url()))
            .await?;
        let Some(mut details) = parse_details(&doc, &base, slug)? else {
            let mut unchanged = manga;
            unchanged.initialized = true;
            return Ok(MangaUpdate {
                manga: unchanged,
                chapters,
                related: None,
            });
        };
        details.initialized = true;
        let chapters = chapter_payload(&doc, slug)?.unwrap_or(chapters);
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
        let manga_url = manga.map(|manga| self.manga_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, _) = self.get_doc(self.chapter_url(chapter)).await?;
        let Some(payload) =
            extract_next_js(&doc, &has_fields(&["chapter", "encryptedMap", "mapNonce"]))
        else {
            return Ok(Vec::new());
        };
        let payload: ReaderPayload = serde_json::from_value(payload)
            .map_err(|error| SourceError::Other(format!("invalid reader payload: {error}")))?;
        let map_data = match (&payload.encrypted_map, &payload.map_nonce) {
            (Some(encrypted), Some(nonce)) => {
                let count =
                    usize::try_from(ReaderPayload::ROWS * ReaderPayload::COLS).unwrap_or_default();
                Some(
                    decode_map(encrypted, nonce, count)?
                        .iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(","),
                )
            }
            _ => None,
        };
        let mut pages: Vec<&ReaderPage> = payload.chapter.pages.iter().collect();
        pages.sort_by_key(|page| page.page_order);
        Ok(pages
            .iter()
            .enumerate()
            .map(|(index, page)| {
                let image_url = match (page.is_scrambled, &map_data) {
                    (true, Some(map)) => format!(
                        "{}#mm:{}:{}:{}",
                        page.image_url,
                        page.scramble_rows.unwrap_or(ReaderPayload::ROWS),
                        page.scramble_cols.unwrap_or(ReaderPayload::COLS),
                        map
                    ),
                    _ => page.image_url.clone(),
                };
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                }
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let raw_url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let (request_url, tiles) = image_request(&raw_url);
        let response = self.net.send(Request::get(request_url)).await?.success()?;
        let fetched = match tiles {
            Some((rows, cols, map)) => Fetched {
                content_type: "image/png".to_owned(),
                body: unscramble(&response.body, rows, cols, &map)?,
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

fn custom_base_url(text: &str) -> String {
    let value = text.trim();
    if value.is_empty() {
        return BASE_URL.to_owned();
    }
    let Ok(url) = Url::parse(value) else {
        return BASE_URL.to_owned();
    };
    if !matches!(url.scheme(), "http" | "https") {
        return BASE_URL.to_owned();
    }
    let default_port = if url.scheme() == "https" { 443 } else { 80 };
    match (url.host_str(), url.port()) {
        (Some(host), Some(port)) if port != default_port => {
            format!("{}://{host}:{port}", url.scheme())
        }
        (Some(host), _) => format!("{}://{host}", url.scheme()),
        _ => BASE_URL.to_owned(),
    }
}

fn parse_count(raw: &str) -> Option<i64> {
    let value = raw.trim().trim_start_matches(|c: char| !c.is_ascii_digit());
    let (digits, suffix) = value.split_at(
        value
            .find(|c: char| !c.is_ascii_digit() && !matches!(c, ',' | '.'))
            .unwrap_or(value.len()),
    );
    let scale = match suffix
        .trim()
        .chars()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
    {
        'k' => 1000,
        'm' => 1_000_000,
        'b' => 1_000_000_000,
        _ => return digits.replace([',', '.'], "").parse().ok(),
    };
    let value = digits.replace(',', ".").parse::<f64>().ok()? * f64::from(scale);
    format!("{value:.0}").parse().ok()
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_keep_the_last_segment() {
        assert_eq!(
            slug_of("mokushiroku-no-yonkishi"),
            "mokushiroku-no-yonkishi"
        );
        assert_eq!(slug_of("/manga/some-slug"), "some-slug");
    }

    #[test]
    fn image_fragments_are_split_off_the_request_url() {
        let (url, tiles) = image_request("https://cdn.example/page-1.webp#mm:8:8:1,2,3");
        assert_eq!(url, "https://cdn.example/page-1.webp");
        assert_eq!(tiles, Some((8, 8, vec![1, 2, 3])));
        let (url, tiles) = image_request("https://cdn.example/page-1.webp");
        assert_eq!(url, "https://cdn.example/page-1.webp");
        assert_eq!(tiles, None);
        let (url, tiles) = image_request("https://cdn.example/page-1.webp#other");
        assert_eq!(url, "https://cdn.example/page-1.webp#other");
        assert_eq!(tiles, None);
    }

    #[test]
    fn custom_base_urls_are_reduced_to_their_origin() {
        assert_eq!(custom_base_url(""), BASE_URL);
        assert_eq!(
            custom_base_url("https://other.example/some/path"),
            "https://other.example"
        );
        assert_eq!(
            custom_base_url("http://other.example:8080/x"),
            "http://other.example:8080"
        );
        assert_eq!(custom_base_url("nonsense"), BASE_URL);
    }
}
