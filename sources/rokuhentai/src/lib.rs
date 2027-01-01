#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::NaiveDateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{Element, ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://rokuhentai.com";
const SOURCE_ID: i64 = 6_773_816_792_833_894_188;
const PREF_THUMBNAIL: &str = "THUMBNAIL";
const DATE_FORMAT: &str = "%b %e, %Y, %l:%M %P";

static OFFSETS: LazyLock<Mutex<HashMap<String, String>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static IMAGE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"^background-image: url\("(.+?)"\);$"#).ok());

const FILTER_HEADERS: &[&str] = &[
    "Search How-To:",
    "• Search for a phrase in manga titles: this is a title.",
    "• Search for manga titles containing all phrases (double quotes are required to separate phrases): \"this foo\" \"that bar\".",
    "• Exclude manga titles containing a phrase with \"-\" (double quotes are required): -\"this is excluded\".",
    "• Filter mangas by tag: group:foo.",
    "• You must double-quote a tag if it contains spaces: parody:\"foo bar\".",
    "• Filter mangas by date: after:2000-01-01 before:2000-02.",
    "• Negate a filter with \"-\": -language:foo.",
];

pub struct Rokuhentai {
    info: SourceInfo,
    net: Net,
    thumbnail: Mutex<bool>,
}

impl Rokuhentai {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Roku Hentai".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("Roku Hentai ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            thumbnail: Mutex::new(false),
        }
    }

    fn use_thumbnails(&self) -> bool {
        self.thumbnail.lock().is_ok_and(|guard| *guard)
    }

    fn preferences_with(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(PREF_THUMBNAIL.to_owned()),
            title: Some("Use thumbnails instead of the original images".to_owned()),
            summary: Some(
                "After enabling, each page of the manga will display smaller and blurrier thumbnail."
                    .to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(self.use_thumbnails()),
            default: false,
        }]
    }

    fn parse_mangas_page(response: &Response) -> Result<MangasPage, SourceError> {
        let content_type = response
            .header("content-type")
            .unwrap_or_default()
            .to_owned();
        let selector = parse_selector(".mdc-card > .site-popunder-ad-slot")?;
        let mangas = if content_type.contains("text/html") {
            let base = Url::parse(&response.url)
                .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
            let doc = Html::parse_document(&response.text());
            let mut mangas = Vec::new();
            for element in doc.select(&selector) {
                mangas.push(parse_manga(element, &base)?);
            }
            mangas
        } else {
            let result: SearchResult = serde_json::from_str(&response.text())
                .map_err(|error| SourceError::Other(format!("invalid search json: {error}")))?;
            let base = Url::parse(BASE_URL)
                .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
            let mut mangas = Vec::new();
            for card in result.manga_cards {
                let doc = Html::parse_document(&card);
                let element = doc
                    .select(&selector)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing manga card".to_owned()))?;
                mangas.push(parse_manga(element, &base)?);
            }
            mangas
        };
        if let Some(last) = mangas.last() {
            let key = query_parameter(&response.url, "q")
                .map_or_else(|| "popular".to_owned(), |query| format!("search:{query}"));
            store_offset(&key, &manga_id(&last.url));
        }
        let has_next_page = !mangas.is_empty();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn get_doc(&self, url: String) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()))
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

#[derive(serde::Deserialize)]
struct SearchResult {
    #[serde(rename = "manga-cards")]
    manga_cards: Vec<String>,
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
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

fn query_parameter(url: &str, key: &str) -> Option<String> {
    Url::parse(url)
        .ok()?
        .query_pairs()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.into_owned())
}

fn store_offset(key: &str, value: &str) {
    if let Ok(mut offsets) = OFFSETS.lock() {
        offsets.insert(key.to_owned(), value.to_owned());
    }
}

fn offset(key: &str) -> Option<String> {
    OFFSETS
        .lock()
        .ok()
        .and_then(|offsets| offsets.get(key).cloned())
}

fn manga_id(url: &str) -> String {
    let tail = url.rsplit('/').next().unwrap_or(url);
    tail.split('#').next().unwrap_or(tail).to_owned()
}

fn parse_manga(element: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let captions = parse_selector(".mdc-typography--caption")?;
    let caption = element
        .select(&captions)
        .find(|caption| caption.next_sibling_element().is_none())
        .ok_or_else(|| SourceError::Other("missing manga card caption".to_owned()))?;
    let text = jsoup_text(caption);
    let parts: Vec<&str> = text.split(" images ").collect();
    if parts.len() < 2 {
        return Err(SourceError::Other(format!(
            "invalid manga card caption {text}"
        )));
    }
    let href = abs_url(base, element, "href");
    let head = href
        .rsplit_once('/')
        .map_or(href.as_str(), |(head, _)| head);
    let url = format!(
        "{head}#{},{}",
        *parts.first().ok_or(SourceError::NotFound)?,
        parse_date(parts.get(1).ok_or(SourceError::NotFound)?)
    );
    let title = element
        .select(&parse_selector(".site-manga-card__title--primary")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga card title".to_owned()))?;
    let thumbnail_url = element
        .select(&parse_selector(".mdc-card__media")?)
        .next()
        .and_then(|media| media.attr("style"))
        .and_then(style_image);
    Ok(SManga {
        url: strip_domain(&url),
        title: Some(title),
        thumbnail_url,
        ..SManga::default()
    })
}

fn style_image(style: &str) -> Option<String> {
    let captures = IMAGE_RE.as_ref()?.captures(style)?;
    captures.get(1).map(|group| group.as_str().to_owned())
}

fn parse_date(text: &str) -> i64 {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let lowered = normalized.to_lowercase();
    NaiveDateTime::parse_from_str(&lowered, DATE_FORMAT)
        .map_or(0, |date| date.and_utc().timestamp_millis())
}

fn genre_from_chips(doc: &Html) -> Result<(Option<String>, Option<String>), SourceError> {
    let mut genres = Vec::new();
    let mut author = None;
    for chip in doc.select(&parse_selector(".mdc-chip")?) {
        let text = jsoup_text(chip);
        let parts: Vec<&str> = text.split(": ").collect();
        let (Some(key), Some(value)) = (parts.first(), parts.get(1)) else {
            return Err(SourceError::Other(format!("invalid tag chip {text}")));
        };
        if *key == "artist" {
            author = Some((*value).to_owned());
        }
        if value.contains(' ') {
            genres.push(format!("{key}: \"{value}\""));
        } else {
            genres.push(text);
        }
    }
    let joined = genres.join(", ");
    Ok((
        if joined.is_empty() {
            None
        } else {
            Some(joined)
        },
        author,
    ))
}

#[async_trait]
impl Source for Rokuhentai {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(FILTER_HEADERS
            .iter()
            .map(|name| Filter::Header {
                name: (*name).to_owned(),
            })
            .collect())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences_with())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(enabled) = value
            && let Ok(mut guard) = self.thumbnail.lock()
        {
            *guard = enabled;
        }
        Ok(self.preferences_with())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = if page == 1 {
            format!("{BASE_URL}/")
        } else {
            let next = offset("popular").unwrap_or_default();
            format!("{BASE_URL}/_search?p={next}")
        };
        let response = self.net.send(Request::get(url)).await?.success()?;
        Self::parse_mangas_page(&response)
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
        let url = if page > 1 {
            let next = offset(&format!("search:{query}")).unwrap_or_default();
            format!("{BASE_URL}/_search?q={}&p={next}", encode_component(query))
        } else {
            format!("{BASE_URL}/?q={}", encode_component(query))
        };
        let response = self.net.send(Request::get(url)).await?.success()?;
        Self::parse_mangas_page(&response)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut manga = manga;
        if fetch_details {
            let doc = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
            let media = doc
                .select(&parse_selector(".site-manga-info .mdc-card__media")?)
                .next()
                .ok_or_else(|| SourceError::Other("missing cover".to_owned()))?;
            manga.thumbnail_url = media.attr("style").and_then(style_image);
            let titles: Vec<String> = doc
                .select(&parse_selector(".site-manga-info__info h6")?)
                .map(jsoup_text)
                .collect();
            manga.description = titles.get(1).cloned().filter(|title| !title.is_empty());
            let (genre, author) = genre_from_chips(&doc)?;
            manga.genre = genre;
            if author.is_some() {
                manga.artist = author;
            }
            manga.status = 2;
            manga.update_strategy = UpdateStrategy::OnlyFetchOnce;
        }
        let chapter = SChapter {
            url: manga_id(&manga.url),
            name: manga.title.clone().unwrap_or_default(),
            date_upload: chapter_date(&manga.url)?,
            chapter_number: 0.0,
            scanlator: Some(format!("{}P", image_count(&manga.url))),
            ..SChapter::default()
        };
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters: vec![chapter],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/{}/0#top-to-bottom", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let scanlator = chapter
            .scanlator
            .as_deref()
            .ok_or_else(|| SourceError::Other("missing chapter scanlator".to_owned()))?;
        let size = scanlator
            .split('P')
            .next()
            .unwrap_or(scanlator)
            .parse::<i32>()
            .map_err(|error| SourceError::Other(format!("invalid page count: {error}")))?;
        let path = if self.use_thumbnails() {
            "page-thumbnails"
        } else {
            "pages"
        };
        Ok((0..size)
            .map(|index| Page {
                index,
                url: String::new(),
                image_url: Some(format!(
                    "{BASE_URL}/_images/{path}/{}/{index}.jpg",
                    chapter.url
                )),
                music_key: None,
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
        let url = self.image_url(page).await?;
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

fn image_count(url: &str) -> String {
    let after_hash = url.split('#').nth(1).unwrap_or(url);
    after_hash
        .split(',')
        .next()
        .unwrap_or(after_hash)
        .to_owned()
}

fn chapter_date(url: &str) -> Result<i64, SourceError> {
    let raw = url.split(',').nth(1).unwrap_or(url);
    raw.parse::<i64>()
        .map_err(|error| SourceError::Other(format!("invalid chapter date {raw}: {error}")))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_urls_carry_the_image_count_and_upload_date() {
        let base = Url::parse("https://rokuhentai.com/").unwrap();
        let html = Html::parse_document(
            r#"<div class="mdc-card"><a class="site-popunder-ad-slot" href="https://rokuhentai.com/d4tpkm/0">
            <div class="mdc-card__media" style="background-image: url(&quot;https://rokuhentai.com/_images/cover-thumbnails/d4tpkm.jpg&quot;);"></div>
            <div class="site-manga-card__title"><div class="site-manga-card__title--primary">Chronostasis</div>
            <div class="mdc-typography--caption">33 images <span></span> Dec  6, 2026,  7:18 pm</div></div>
            </a></div>"#,
        );
        let element = html
            .select(&parse_selector(".mdc-card > .site-popunder-ad-slot").unwrap())
            .next()
            .unwrap();
        let manga = parse_manga(element, &base).unwrap();
        assert_eq!(manga.url, "/d4tpkm#33,1796584680000");
        assert_eq!(manga.title.as_deref(), Some("Chronostasis"));
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://rokuhentai.com/_images/cover-thumbnails/d4tpkm.jpg")
        );
        assert_eq!(manga_id(&manga.url), "d4tpkm");
    }

    #[test]
    fn card_dates_are_parsed_as_us_am_pm() {
        assert_eq!(parse_date("Dec 6, 2026, 7:18 pm"), 1_796_584_680_000);
        assert_eq!(parse_date("Dec  6, 2026,  6:52 pm"), 1_796_583_120_000);
        assert_eq!(parse_date("nonsense"), 0);
    }

    #[test]
    fn chip_tags_are_quoted_when_they_contain_spaces() {
        let html = Html::parse_document(
            r#"<div class="mdc-chip"><a>kind: doujinshi</a></div>
            <div class="mdc-chip"><a>parody: chou kaguya-hime</a></div>
            <div class="mdc-chip"><a>artist: someone here</a></div>
            <div class="mdc-chip"><a>female: yuri</a></div>"#,
        );
        let (genre, author) = genre_from_chips(&html).unwrap();
        assert_eq!(
            genre.as_deref(),
            Some(
                "kind: doujinshi, parody: \"chou kaguya-hime\", artist: \"someone here\", female: yuri"
            )
        );
        assert_eq!(author.as_deref(), Some("someone here"));
    }

    #[test]
    fn chapter_fields_come_out_of_the_manga_url() {
        let url = "/d4tpkm#33,1796584680000";
        assert_eq!(manga_id(url), "d4tpkm");
        assert_eq!(chapter_date(url).unwrap(), 1_796_584_680_000);
        assert_eq!(image_count(url), "33");
        assert!(chapter_date("/zzzz-missing").is_err());
    }

    #[test]
    fn offsets_are_kept_for_the_next_page() {
        store_offset("popular", "edx0xy");
        assert_eq!(offset("popular").as_deref(), Some("edx0xy"));
        assert_eq!(offset("search:love"), None);
    }

    #[test]
    fn search_urls_percent_encode_the_query() {
        assert_eq!(encode_component("love"), "love");
        assert_eq!(encode_component("chou kaguya"), "chou%20kaguya");
    }
}
