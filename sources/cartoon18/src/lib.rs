#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{CaseSensitivity, ElementRef, Html, Node, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.cartoon18.com";
const SOURCE_ID: i64 = 28_664_779_574_072_063;
const PREF_ZH_HANT: &str = "ZH_HANT";
const SORT_TITLE: &str = "Sort by";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Latest", "created"),
    ("Popular", "hits"),
    ("Recommended", "score"),
    ("Best", "likes"),
];
const DEFAULT_SORT: usize = 2;

#[derive(Clone, Deserialize)]
struct Keyword {
    name: String,
    value: String,
}

pub struct Cartoon18 {
    info: SourceInfo,
    net: Net,
    use_trad: Mutex<bool>,
    keywords: Mutex<Option<Vec<Keyword>>>,
}

impl Cartoon18 {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Cartoon18".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Cartoon18 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            use_trad: Mutex::new(false),
            keywords: Mutex::new(None),
        }
    }

    fn use_trad(&self) -> bool {
        self.use_trad.lock().is_ok_and(|value| *value)
    }

    fn base_url_with_lang(&self) -> String {
        if self.use_trad() {
            BASE_URL.to_owned()
        } else {
            format!("{BASE_URL}/zh-hans")
        }
    }

    async fn document(&self, url: String) -> Result<Response, SourceError> {
        self.net.send(Request::get(url)).await?.success()
    }

    async fn parse_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.document(url).await?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_keywords(&self) -> Result<Vec<Keyword>, SourceError> {
        if let Ok(cache) = self.keywords.lock()
            && let Some(keywords) = cache.as_ref()
        {
            return Ok(keywords.clone());
        }
        let url = format!("{}/category", self.base_url_with_lang());
        let (doc, _base) = self.parse_document(url).await?;
        let buttons = {
            let selector = parse_selector("div.content a.btn")?;
            doc.select(&selector).collect::<Vec<_>>()
        };
        let mut keywords = Vec::new();
        for button in buttons {
            let href = button.attr("href").unwrap_or_default();
            let name = jsoup_text(button).trim().to_owned();
            if name.is_empty() || href.is_empty() {
                continue;
            }
            let last = href.rsplit('/').next().unwrap_or_default();
            keywords.push(Keyword {
                name,
                value: percent_decode(last).unwrap_or_else(|| last.to_owned()),
            });
        }
        if let Ok(mut cache) = self.keywords.lock() {
            *cache = Some(keywords.clone());
        }
        Ok(keywords)
    }

    fn manga_url(manga: &SManga) -> String {
        resolve(BASE_URL, &manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        resolve(BASE_URL, &chapter.url)
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base_host = base_host();
        if normalize_host(url.host_str().unwrap_or_default()) != base_host {
            return Ok(None);
        }
        let path = url.path();
        if !path.starts_with("/v/") && !path.starts_with("/zh-hans/v/") {
            return Ok(None);
        }
        let manga = SManga {
            url: path.to_owned(),
            ..SManga::default()
        };
        Ok(Some(self.update(&manga).await?.manga))
    }

    async fn update(&self, manga: &SManga) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.parse_document(Self::manga_url(manga)).await?;
        let details = Self::details(&doc, &base, manga)?;
        let chapters = chapters(&doc)?;
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    fn details(doc: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
        let mut details = manga.clone();
        let title_selector = parse_selector("div.content h1.title")?;
        let title = doc
            .select(&title_selector)
            .next()
            .map_or_default(|element| own_text(element).trim().to_owned());
        if !title.is_empty() {
            details.title = Some(title);
        } else if details.title.as_deref().is_none_or(str::is_empty) {
            return Err(SourceError::Other("Missing manga title".to_owned()));
        }
        if let Some(image) = doc
            .select(&parse_selector("div.content h1.title ~ div.row a img")?)
            .next()
        {
            let source = abs_url(base, image, "src");
            details.thumbnail_url = Some(if source.is_empty() {
                abs_url(base, image, "data-src")
            } else {
                source
            });
        }
        let authors = marked_spans(doc, "i.fa-user")?;
        if let Some(author) = authors.get(1) {
            let author = jsoup_text(*author).trim().to_owned();
            if !author.is_empty() {
                details.author = Some(space_after_comma(&author));
            }
        }
        let descriptions = marked_spans(doc, "i.fa-list")?;
        if let Some(description) = descriptions.get(1) {
            let description = jsoup_text(*description).trim().to_owned();
            if !description.is_empty() {
                details.description = Some(description);
            }
        }
        let genres = tagged_genres(doc)?;
        if !genres.is_empty() {
            details.genre = Some(genres.join(", "));
        }
        details.initialized = true;
        Ok(details)
    }
}

fn base_host() -> &'static str {
    "cartoon18.com"
}

fn normalize_host(host: &str) -> String {
    host.strip_prefix("www.").unwrap_or(host).to_owned()
}

fn marked_spans<'a>(doc: &'a Html, marker: &str) -> Result<Vec<ElementRef<'a>>, SourceError> {
    let containers = parse_selector("div.content h1.title ~ div.row div.my-2")?;
    let marker = parse_selector(marker)?;
    let spans = parse_selector("span")?;
    let mut out = Vec::new();
    for container in doc.select(&containers) {
        if container.select(&marker).next().is_some() {
            out.extend(container.select(&spans));
        }
    }
    Ok(out)
}

fn tagged_genres(doc: &Html) -> Result<Vec<String>, SourceError> {
    let containers = parse_selector("div.content h1.title ~ div.row div.my-2")?;
    let marker = parse_selector("i.fa-tag")?;
    let spans = parse_selector("span")?;
    let anchors = parse_selector("a")?;
    let mut out = Vec::new();
    for container in doc.select(&containers) {
        if container.select(&marker).next().is_none() {
            continue;
        }
        for span in container.select(&spans) {
            if span.select(&anchors).next().is_none() {
                continue;
            }
            for anchor in span.select(&anchors) {
                let text = anchor.text().collect::<String>();
                let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                if !text.is_empty() {
                    out.push(text);
                }
            }
        }
    }
    Ok(out)
}

fn chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let selector = parse_selector("div.content h1.title + div a")?;
    let mut out = Vec::new();
    for element in doc.select(&selector) {
        let name = jsoup_text(element).trim().to_owned();
        if name.is_empty() {
            continue;
        }
        out.push(SChapter {
            url: element.attr("href").unwrap_or_default().to_owned(),
            name,
            ..SChapter::default()
        });
    }
    out.reverse();
    Ok(out)
}

fn manga_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cards = parse_selector("#videos div.card")?;
    let mut mangas = Vec::new();
    for card in doc.select(&cards) {
        let visited = parse_selector("a.visited")?;
        let link = card
            .select(&parse_selector(".lines-2 a")?)
            .next()
            .or_else(|| card.select(&visited).next());
        let Some(link) = link else {
            continue;
        };
        let title = jsoup_text(link).trim().to_owned();
        if title.is_empty() {
            continue;
        }
        let thumbnail_url = card
            .select(&parse_selector(".embed-responsive img, img")?)
            .next()
            .map(|image| {
                let lazy = abs_url(base, image, "data-src");
                if lazy.is_empty() {
                    abs_url(base, image, "src")
                } else {
                    lazy
                }
            });
        let mut genres = Vec::new();
        for badge in card.select(&parse_selector(".card-body div a.badge")?) {
            let text = jsoup_text(badge).trim().to_owned();
            if !text.is_empty() {
                genres.push(text);
            }
        }
        mangas.push(SManga {
            url: link.attr("href").unwrap_or_default().to_owned(),
            title: Some(title),
            thumbnail_url,
            genre: (!genres.is_empty()).then(|| genres.join(", ")),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        });
    }
    let next = parse_selector("nav .pagination .next")?;
    let last_page = doc.select(&next).next().is_none_or(|element| {
        element
            .value()
            .has_class("disabled", CaseSensitivity::AsciiCaseInsensitive)
    });
    Ok(MangasPage {
        mangas,
        has_next_page: !last_page,
    })
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw = element.text().collect::<String>();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(inner) if inner.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(selector) = Selector::parse("base[href]")
        && let Some(element) = doc.select(&selector).next()
        && let Some(href) = element.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn abs_url(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    match element.attr(attribute).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(String::from),
        _ => String::new(),
    }
}

fn resolve(base: &str, path: &str) -> String {
    Url::parse(base)
        .ok()
        .and_then(|url| url.join(path).ok())
        .map_or_else(|| format!("{base}{path}"), String::from)
}

fn space_after_comma(text: &str) -> String {
    static COMMA: std::sync::LazyLock<Option<Regex>> =
        std::sync::LazyLock::new(|| Regex::new(r",(\S)").ok());
    COMMA.as_ref().map_or_else(
        || text.to_owned(),
        |regex| regex.replace_all(text, ", $1").into_owned(),
    )
}

fn percent_decode(raw: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(raw.len());
    let mut chars = raw.bytes();
    while let Some(byte) = chars.next() {
        if byte != b'%' {
            bytes.push(byte);
            continue;
        }
        let high = chars.next().and_then(hex_value)?;
        let low = chars.next().and_then(hex_value)?;
        bytes.push(high * 16 + low);
    }
    String::from_utf8(bytes).ok()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn http_url(query: &str) -> Option<Url> {
    let trimmed = query.trim();
    if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
        return None;
    }
    Url::parse(trimmed).ok()
}

fn select_state(filters: &[FilterChange], position: i32, default: usize) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(default)
}

#[async_trait]
impl Source for Cartoon18 {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut filters = vec![Filter::Select {
            name: SORT_TITLE.to_owned(),
            values: SORT_OPTIONS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: i32::try_from(DEFAULT_SORT).unwrap_or(0),
        }];
        let cached = self.keywords.lock().ok().and_then(|cache| cache.clone());
        if let Some(keywords) = cached.filter(|keywords| !keywords.is_empty()) {
            let mut values = vec!["None".to_owned()];
            values.extend(keywords.into_iter().map(|keyword| keyword.name));
            filters.push(Filter::Select {
                name: "Keyword".to_owned(),
                values,
                default: 0,
            });
            return Ok(filters);
        }
        let _preload = self.fetch_keywords().await;
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
        Ok(filters)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::SwitchPreference {
            key: Some(PREF_ZH_HANT.to_owned()),
            title: Some("Use Traditional Chinese".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(self.use_trad()),
            default: false,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(enabled) = value
            && let Ok(mut use_trad) = self.use_trad.lock()
        {
            *use_trad = enabled;
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}?sort=hits&page={page}", self.base_url_with_lang());
        let (doc, base) = self.parse_document(url).await?;
        manga_page(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}?sort=created&page={page}", self.base_url_with_lang());
        let (doc, base) = self.parse_document(url).await?;
        manga_page(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = http_url(query) {
            return Ok(match self.get_manga_by_url(&url).await? {
                Some(manga) => MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                },
                None => MangasPage::default(),
            });
        }
        let blank = query.trim().is_empty();
        let sort = select_state(filters, 0, DEFAULT_SORT);
        let keyword = select_state(filters, 1, 0);
        let keyword_value = self
            .keywords
            .lock()
            .ok()
            .and_then(|cache| cache.clone())
            .and_then(|keywords| {
                keywords
                    .get(keyword.wrapping_sub(1))
                    .map(|k| k.value.clone())
            })
            .unwrap_or_default();

        let mut url = Url::parse(&self.base_url_with_lang())
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            if !blank {
                pairs.append_pair("q", query.trim());
            }
            pairs.append_pair("page", &page.to_string());
            if let Some((_, value)) = SORT_OPTIONS
                .get(sort)
                .filter(|(_, value)| !value.is_empty())
            {
                pairs.append_pair("sort", value);
            }
            if blank && !keyword_value.is_empty() {
                pairs.append_pair("q", &keyword_value);
            }
        }
        if let Some(query) = url.query().map(|query| query.replace('+', "%20")) {
            url.set_query(Some(&query));
        }
        let (doc, base) = self.parse_document(url.into()).await?;
        manga_page(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let _ = chapters;
        self.update(&manga).await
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
        let (doc, base) = self.parse_document(Self::chapter_url(chapter)).await?;
        let selector = parse_selector("div#app > div > a img, div#app img")?;
        let mut pages = Vec::new();
        for image in doc.select(&selector) {
            let source = abs_url(&base, image, "src");
            let url = if source.is_empty() {
                abs_url(&base, image, "data-src")
            } else {
                source
            };
            pages.push(Page {
                index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            });
        }
        Ok(pages)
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
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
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

    fn source() -> Cartoon18 {
        Cartoon18::new("zh", Net::Tape("unused".into()), Arc::new(|| 0))
    }

    #[test]
    fn language_prefix_follows_the_traditional_preference() {
        let source = source();
        assert_eq!(
            source.base_url_with_lang(),
            "https://www.cartoon18.com/zh-hans"
        );
        *source.use_trad.lock().unwrap() = true;
        assert_eq!(source.base_url_with_lang(), "https://www.cartoon18.com");
    }

    #[test]
    fn resolves_relative_manga_and_chapter_paths() {
        assert_eq!(
            Cartoon18::manga_url(&SManga {
                url: "/zh-hans/v/kweLM".to_owned(),
                ..SManga::default()
            }),
            "https://www.cartoon18.com/zh-hans/v/kweLM"
        );
        assert_eq!(
            Cartoon18::chapter_url(&SChapter {
                url: "/zh-hans/story/225444/full".to_owned(),
                ..SChapter::default()
            }),
            "https://www.cartoon18.com/zh-hans/story/225444/full"
        );
    }

    #[test]
    fn adds_a_space_after_commas_like_the_original_regex() {
        assert_eq!(space_after_comma("a,b,c"), "a, b, c");
        assert_eq!(space_after_comma("a, b"), "a, b");
        assert_eq!(space_after_comma("拖动'),读"), "拖动'), 读");
    }

    #[test]
    fn decodes_percent_escapes_and_keeps_plain_values() {
        assert_eq!(
            percent_decode("%E5%AE%8C%E7%BB%93"),
            Some("完结".to_owned())
        );
        assert_eq!(percent_decode("plain"), Some("plain".to_owned()));
        assert_eq!(percent_decode("bad%zz"), None);
        assert_eq!(percent_decode("cut%4"), None);
    }

    #[test]
    fn select_state_falls_back_to_the_default() {
        let changes = [FilterChange {
            position: 0,
            select_state: Some(1),
            ..FilterChange::default()
        }];
        assert_eq!(select_state(&changes, 0, DEFAULT_SORT), 1);
        assert_eq!(select_state(&changes, 1, 2), 2);
    }

    #[test]
    fn own_text_skips_child_element_text() {
        let doc =
            Html::parse_document("<h1 class='title'>Title <button>42</button></h1><p>x<br>y</p>");
        let header = doc
            .select(&parse_selector("h1.title").unwrap())
            .next()
            .unwrap();
        assert_eq!(own_text(header), "Title");
        let paragraph = doc.select(&parse_selector("p").unwrap()).next().unwrap();
        assert_eq!(own_text(paragraph), "x y");
    }

    #[test]
    fn accepts_only_site_manga_paths() {
        assert!(http_url("https://example.com").is_some());
        assert!(http_url(" love ").is_none());
        assert_eq!(normalize_host("www.cartoon18.com"), base_host());
        assert_ne!(normalize_host("example.com"), base_host());
    }
}
