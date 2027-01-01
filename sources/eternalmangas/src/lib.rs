use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://eternalmangas.org";
const SOURCE_ID: i64 = 5_749_284_484_000_945_259;
const FILTER_HINT: &str = "Pulse 'Restablecer' para cargar los filtros";
const NOVEL_TYPE: &str = "Novela";
const NOVEL_TYPE_VALUE: &str = "novel";

const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_CANCELLED: i32 = 5;
const STATUS_ON_HIATUS: i32 = 6;

const FILTER_TITLES: &[(&str, &str)] =
    &[("type", "Tipo"), ("status", "Estado"), ("genre", "Género")];

struct FilterGroup {
    param: &'static str,
    options: Vec<(String, String)>,
}

pub struct EternalMangas {
    info: SourceInfo,
    net: Net,
    filter_data: Mutex<Option<Vec<FilterGroup>>>,
}

impl EternalMangas {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "EternalMangas".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("EternalMangas ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            filter_data: Mutex::new(None),
        }
    }

    fn cached_filters(&self) -> Option<Vec<FilterGroup>> {
        self.filter_data
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().map(|groups| clone_groups(groups)))
    }

    async fn load_filter_data(&self) -> Result<Vec<FilterGroup>, SourceError> {
        let (doc, _) = self.get_doc(&format!("{BASE_URL}/series")).await?;
        let mut groups = Vec::new();
        for (param, _) in FILTER_TITLES {
            let selector = selector(&format!("form select[name={param}] option"))?;
            let options: Vec<(String, String)> = doc
                .select(&selector)
                .map(|option| {
                    (
                        jsoup_text(option),
                        option.attr("value").unwrap_or_default().to_owned(),
                    )
                })
                .filter(|(_, value)| !(*param == "type" && value == NOVEL_TYPE_VALUE))
                .collect();
            if !options.is_empty() {
                groups.push(FilterGroup { param, options });
            }
        }
        if let Ok(mut guard) = self.filter_data.lock() {
            *guard = Some(clone_groups(&groups));
        }
        Ok(groups)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(url)
            .map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))?;
        Ok((doc, base))
    }

    fn search_url(&self, page: i32, query: &str, filters: &[FilterChange]) -> String {
        let mut pairs: Vec<(&str, String)> = Vec::new();
        if !query.trim().is_empty() {
            pairs.push(("search", query.trim().to_owned()));
        }
        for (index, (param, _)) in FILTER_TITLES.iter().enumerate() {
            let position = i32::try_from(index).unwrap_or(i32::MAX);
            let Some(change) = filters.iter().find(|change| change.position == position) else {
                continue;
            };
            let Some(state) = change
                .select_state
                .and_then(|state| usize::try_from(state).ok())
            else {
                continue;
            };
            let Some(groups) = self.cached_filters() else {
                continue;
            };
            let Some(group) = groups.iter().find(|group| group.param == *param) else {
                continue;
            };
            if let Some((_, value)) = group.options.get(state)
                && !value.is_empty()
            {
                pairs.push((param, value.clone()));
            }
        }
        pairs.push(("page", page.to_string()));
        let query_string: String = pairs
            .iter()
            .map(|(key, value)| format!("{key}={}", encode_query_component(value)))
            .collect::<Vec<_>>()
            .join("&");
        format!("{BASE_URL}/series?{query_string}")
    }

    fn manga_url(manga: &SManga) -> Result<String, SourceError> {
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?
            .push("series")
            .push(&manga.url);
        Ok(url.into())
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

fn clone_groups(groups: &[FilterGroup]) -> Vec<FilterGroup> {
    groups
        .iter()
        .map(|group| FilterGroup {
            param: group.param,
            options: group.options.clone(),
        })
        .collect()
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn is_html_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\r' | '\n' | '\u{c}' | '\u{a0}')
}

fn is_invisible(ch: char) -> bool {
    matches!(ch, '\u{ad}' | '\u{200b}' | '\u{feff}')
}

fn normalize_text(text: &str) -> String {
    let visible: String = text.chars().filter(|ch| !is_invisible(*ch)).collect();
    visible
        .split(is_html_space)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_block(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "caption"
            | "dd"
            | "details"
            | "dialog"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "li"
            | "main"
            | "menu"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "summary"
            | "table"
            | "tbody"
            | "td"
            | "th"
            | "thead"
            | "tfoot"
            | "tr"
            | "ul"
    )
}

fn append_text(element: ElementRef<'_>, text: &mut String) {
    for node in element.children() {
        match node.value() {
            Node::Text(node) => text.push_str(&node.text),
            Node::Element(tag) if !matches!(tag.name(), "script" | "style") => {
                let block = is_block(tag.name()) || tag.name() == "br";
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
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    append_text(element, &mut raw);
    normalize_text(&raw)
}

fn own_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    for node in element.children() {
        match node.value() {
            Node::Text(node) => raw.push_str(&node.text),
            Node::Element(tag) if tag.name() == "br" => raw.push(' '),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    normalize_text(&raw)
}

fn attr_or_null(element: ElementRef<'_>, attr: &str) -> Option<String> {
    element
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .filter(|value| !value.is_empty())
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn encode_query_component(input: &str) -> String {
    use std::fmt::Write as _;
    input.bytes().fold(String::new(), |mut out, byte| {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
        out
    })
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

fn path_segment(url: &str, index: usize) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    parsed
        .path_segments()?
        .filter(|segment| !segment.is_empty())
        .nth(index)
        .map(str::to_owned)
}

fn manga_from_card(card: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let href = abs_url(base, card, "href");
    let slug = path_segment(&href, 1)
        .ok_or_else(|| SourceError::Other(format!("unexpected manga url {href}")))?;
    let image_selector = selector("img")?;
    let image = card
        .select(&image_selector)
        .next()
        .ok_or_else(|| SourceError::Other(format!("missing image in {href}")))?;
    let title = attr_or_null(image, "alt")
        .ok_or_else(|| SourceError::Other(format!("missing title in {href}")))?;
    Ok(SManga {
        url: slug,
        title: Some(title),
        thumbnail_url: Some(abs_url(base, image, "src")),
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        ..SManga::default()
    })
}

fn parse_popular(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cards = selector("a.em-popular-card")?;
    let mangas = doc
        .select(&cards)
        .map(|card| manga_from_card(card, base))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

fn parse_catalog(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cards = selector("a.em-series-catalog-card")?;
    let badge = selector(".em-series-type-badge")?;
    let next = selector("a[rel=next]")?;
    let mangas = doc
        .select(&cards)
        .filter(|card| {
            card.select(&badge)
                .next()
                .is_none_or(|badge| jsoup_text(badge) != NOVEL_TYPE)
        })
        .map(|card| manga_from_card(card, base))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next).next().is_some(),
    })
}

fn element_with_strong_own_text<'a>(
    doc: &'a Html,
    needle: &str,
) -> Result<Option<ElementRef<'a>>, SourceError> {
    let items = selector("li")?;
    let strong = selector("strong")?;
    Ok(doc.select(&items).find(|item| {
        item.select(&strong)
            .any(|element| own_text(element).contains(needle))
    }))
}

fn genre_list(doc: &Html) -> Result<Option<String>, SourceError> {
    let badge = selector(".badge")?;
    let tags = selector("#tab-sinopsis .em-badge")?;
    let mut genres = Vec::new();
    if let Some(item) = element_with_strong_own_text(doc, "Tipo:")?
        && let Some(first) = item.select(&badge).next()
    {
        let text = jsoup_text(first);
        if !text.is_empty() {
            genres.push(text);
        }
    }
    genres.extend(doc.select(&tags).map(jsoup_text));
    if genres.is_empty() {
        Ok(None)
    } else {
        Ok(Some(genres.join(", ")))
    }
}

fn parse_status(doc: &Html) -> Result<i32, SourceError> {
    let Some(item) = element_with_strong_own_text(doc, "Estado:")? else {
        return Ok(0);
    };
    Ok(match own_text(item).to_lowercase().as_str() {
        "en emisión" => STATUS_ONGOING,
        "finalizado" => STATUS_COMPLETED,
        "pausado" => STATUS_ON_HIATUS,
        "cancelado" => STATUS_CANCELLED,
        "abandonado" => 7,
        _ => 0,
    })
}

fn alternative_title(doc: &Html) -> Result<Option<String>, SourceError> {
    let paragraphs = selector("p")?;
    let Some(paragraph) = doc.select(&paragraphs).find(|paragraph| {
        paragraph
            .next_siblings()
            .find_map(ElementRef::wrap)
            .is_some_and(|sibling| sibling.value().name() == "h1")
    }) else {
        return Ok(None);
    };
    let text = jsoup_text(paragraph);
    Ok((!text.is_empty()).then_some(text))
}

fn parse_description(doc: &Html) -> Result<Option<String>, SourceError> {
    let resume_selector = selector("#resume-content")?;
    let mut description = doc
        .select(&resume_selector)
        .next()
        .map_or_default(jsoup_text);
    if let Some(alt_title) = alternative_title(doc)? {
        if !description.is_empty() {
            description.push_str("\n\n");
        }
        description.push_str("Título alternativo: ");
        description.push_str(&alt_title);
    }
    Ok((!description.is_empty()).then_some(description))
}

#[derive(Deserialize)]
struct SeriesPayload {
    content: SeriesContent,
}

#[derive(Deserialize)]
struct SeriesContent {
    chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
struct ChapterDto {
    title: String,
    url: ChapterUrl,
    published_at: Option<String>,
}

#[derive(Deserialize)]
struct ChapterUrl {
    url: String,
}

fn parse_timestamp(raw: Option<&str>) -> i64 {
    raw.and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map_or(0, |date| date.timestamp_millis())
}

fn parse_chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let teams = selector("#tab-sinopsis a[href*='/teams/']")?;
    let payload_selector = selector("script#em-v2-payload")?;
    let groups: Vec<String> = doc.select(&teams).map(jsoup_text).collect();
    let scanlator = (!groups.is_empty()).then(|| groups.join(", "));
    let raw = doc
        .select(&payload_selector)
        .next()
        .map(|script| script.text().collect::<String>())
        .ok_or_else(|| SourceError::Other("missing series payload".to_owned()))?;
    let payload: SeriesPayload = serde_json::from_str(&raw)
        .map_err(|error| SourceError::Other(format!("parse series payload: {error}")))?;
    Ok(payload
        .content
        .chapters
        .into_iter()
        .map(|chapter| SChapter {
            url: strip_domain(&chapter.url.url),
            name: chapter.title,
            date_upload: parse_timestamp(chapter.published_at.as_deref()),
            scanlator: scanlator.clone(),
            ..SChapter::default()
        })
        .collect())
}

fn parse_details(doc: &Html, manga: &SManga) -> Result<SManga, SourceError> {
    let title_selector = selector("h1")?;
    let cover_selector = selector("img.em-cover-lg")?;
    let title = doc
        .select(&title_selector)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let base = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    Ok(SManga {
        url: manga.url.clone(),
        title: Some(title),
        thumbnail_url: doc
            .select(&cover_selector)
            .next()
            .map(|img| abs_url(&base, img, "src")),
        genre: genre_list(doc)?,
        status: parse_status(doc)?,
        alt_titles: alternative_title(doc)?.into_iter().collect(),
        description: parse_description(doc)?,
        initialized: true,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        ..SManga::default()
    })
}

fn parse_page_list(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let images = selector("#em-reader-pages img.em-reader-img")?;
    Ok(doc
        .select(&images)
        .enumerate()
        .map(|(index, image)| {
            let data_src = abs_url(base, image, "data-src");
            Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(if data_src.is_empty() {
                    abs_url(base, image, "src")
                } else {
                    data_src
                }),
                music_key: None,
            }
        })
        .collect())
}

fn build_filters(groups: &[FilterGroup]) -> Vec<Filter> {
    groups
        .iter()
        .map(|group| Filter::Select {
            name: FILTER_TITLES
                .iter()
                .find(|(param, _)| *param == group.param)
                .map_or_else(String::new, |(_, title)| (*title).to_owned()),
            values: group.options.iter().map(|(name, _)| name.clone()).collect(),
            default: 0,
        })
        .collect()
}

#[async_trait]
impl Source for EternalMangas {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(groups) = self.cached_filters() {
            return Ok(build_filters(&groups));
        }
        let _preload = self.load_filter_data().await;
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/")).await?;
        parse_popular(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search(page, "", &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = self.search_url(page, query, filters);
        let (doc, base) = self.get_doc(&url).await?;
        parse_catalog(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, _) = self.get_doc(&Self::manga_url(&manga)?).await?;
        Ok(MangaUpdate {
            manga: parse_details(&doc, &manga)?,
            chapters: parse_chapters(&doc)?,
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
        let url = Self::chapter_url(chapter);
        let (doc, base) = self.get_doc(&url).await?;
        parse_page_list(&doc, &base)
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
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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
    fn query_components_encode_like_okhttp() {
        assert_eq!(encode_query_component("love"), "love");
        assert_eq!(encode_query_component("a b"), "a%20b");
        assert_eq!(encode_query_component("ñ&="), "%C3%B1%26%3D");
    }

    #[test]
    fn timestamps_parse_rfc3339_and_fall_back_to_zero() {
        assert_eq!(
            parse_timestamp(Some("2026-12-04T08:41:17-05:00")),
            1_796_391_677_000
        );
        assert_eq!(
            parse_timestamp(Some("2026-10-27T18:29:32Z")),
            1_793_125_772_000
        );
        assert_eq!(parse_timestamp(None), 0);
        assert_eq!(parse_timestamp(Some("not-a-date")), 0);
    }

    #[test]
    fn card_slugs_come_from_the_second_path_segment() {
        assert_eq!(
            path_segment("https://eternalmangas.org/series/love-drug", 1).as_deref(),
            Some("love-drug")
        );
        assert_eq!(path_segment("https://eternalmangas.org/", 1), None);
    }

    #[test]
    fn jsoup_text_joins_blocks_with_spaces() {
        let doc = Html::parse_fragment("<div><p>Uno.</p><p>Dos.</p><p></p></div>");
        let div = doc
            .root_element()
            .select(&Selector::parse("div").unwrap())
            .next();
        assert_eq!(jsoup_text(div.unwrap()), "Uno. Dos.");
    }

    #[test]
    fn own_text_skips_children() {
        let doc = Html::parse_fragment(
            "<li><i class=\"dot\"></i> <strong>Estado:</strong> En emisión</li>",
        );
        let li = doc
            .root_element()
            .select(&Selector::parse("li").unwrap())
            .next();
        assert_eq!(own_text(li.unwrap()), "En emisión");
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
