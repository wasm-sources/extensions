#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://rawdex.net";
const SOURCE_ID: i64 = 7_981_220_701_421_282_731;
const ALT_NAME_PREFIX: &str = "Alternative Names:";

static CHAPTER_NUMBER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\d+(?:\.\d+)?)").ok());
static RELATIVE_DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\d+)\s+(second|minute|hour|day|week|month|year)s?\s+ago").ok());

pub struct RawDEX {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl RawDEX {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "RawDEX".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("RawDEX ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn get_doc(&self, url: String, ensure_success: bool) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?;
        let response = if ensure_success {
            response.success()?
        } else {
            response
        };
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_browse_page(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url, false).await?;
        let card_sel = selector("article.rdx-library-card")?;
        let mangas: Vec<SManga> = doc
            .select(&card_sel)
            .filter_map(|element| browse_manga_from_element(&base, element))
            .collect();
        let next_sel = selector("a.next.page-numbers")?;
        let has_next_page = !mangas.is_empty() && doc.select(&next_sel).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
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

fn browse_manga_from_element(base: &Url, element: ElementRef<'_>) -> Option<SManga> {
    let link_sel = Selector::parse(".rdx-library-card__body h2 a").ok()?;
    let link = element.select(&link_sel).next()?;
    let title = jsoup_text(link);
    if title.is_empty() {
        return None;
    }
    let cover_sel = Selector::parse(".rdx-library-card__cover img").ok()?;
    let thumbnail_url = element
        .select(&cover_sel)
        .next()
        .map(|cover| abs_url(base, cover, "src"));
    Some(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(title),
        thumbnail_url,
        ..SManga::default()
    })
}

fn parse_manga_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title_sel = selector(".rdx-manga-heading h1")?;
    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("Failed to parse title".to_owned()))?;

    let cover_sel = selector("img.rdx-manga-cover")?;
    let thumbnail_url = doc
        .select(&cover_sel)
        .next()
        .map(|cover| abs_url(base, cover, "src"));

    let status_sel = selector(".rdx-manga-status")?;
    let status = match doc
        .select(&status_sel)
        .next()
        .map_or_default(jsoup_text)
        .to_lowercase()
        .as_str()
    {
        "on-going" => 1,
        "end" => 2,
        _ => 0,
    };

    let meta_sel = selector("dl.rdx-manga-meta div")?;
    let term_sel = selector("dt")?;
    let value_sel = selector("dd")?;
    let mut author = None;
    let mut artist = None;
    for element in doc.select(&meta_sel) {
        let value = element.select(&value_sel).next().map_or_default(jsoup_text);
        let key = element
            .select(&term_sel)
            .next()
            .map_or_default(jsoup_text)
            .to_lowercase();
        match key.as_str() {
            "author" => author = Some(value),
            "artist" => artist = Some(value),
            _ => {}
        }
    }

    let tags_sel = selector(".rdx-manga-tags a")?;
    let genre = doc
        .select(&tags_sel)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    let genre = (!genre.is_empty()).then_some(genre);

    let alt_sel = selector(".rdx-manga-alternative")?;
    let alt_names: Vec<String> =
        doc.select(&alt_sel)
            .next()
            .map(jsoup_text)
            .map_or_else(Vec::new, |text| {
                text.split(['/', ';'])
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned)
                    .collect()
            });

    let summary_sel = selector(".rdx-manga-summary")?;
    let mut description = String::new();
    if let Some(summary) = doc
        .select(&summary_sel)
        .next()
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
    {
        description.push_str(&summary);
    }
    if !alt_names.is_empty() {
        if !description.is_empty() {
            description.push_str("\n\n");
        }
        description.push_str(ALT_NAME_PREFIX);
        description.push('\n');
        let lines: Vec<String> = alt_names.iter().map(|name| format!("- {name}")).collect();
        description.push_str(&lines.join("\n"));
    }
    let description = (!description.is_empty()).then_some(description);

    Ok(SManga {
        url: String::new(),
        title: Some(title),
        thumbnail_url,
        status,
        author,
        artist,
        alt_titles: alt_names,
        genres: genre
            .as_deref()
            .map_or_else(Vec::new, |s| s.split(", ").map(str::to_owned).collect()),
        genre,
        description,
        ..SManga::default()
    })
}

fn parse_chapter_list(doc: &Html, base: &Url, now: i64) -> Result<Vec<SChapter>, SourceError> {
    let row_sel = selector(".rdx-chapter-list > a.rdx-chapter-row")?;
    let label_sel = selector(".rdx-chapter-row__label")?;
    let date_sel = selector(".rdx-chapter-row__date")?;
    let mut chapters = Vec::new();
    for element in doc.select(&row_sel) {
        let name = element
            .select(&label_sel)
            .next()
            .map(jsoup_text)
            .filter(|name| !name.is_empty());
        let Some(name) = name else {
            continue;
        };
        let date_upload = element
            .select(&date_sel)
            .next()
            .map(jsoup_text)
            .map_or(0, |date| parse_relative_date(&date, now));
        let value = chapter_number(&name);
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, element, "href")),
            number: Some(ext_common::metadata::chapter_number_string(
                if value < 0.0 { f64::NAN } else { value },
            )),
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "The legacy chapter number is f32"
            )]
            chapter_number: value as f32,
            name,
            scanlator: None,
            date_upload,
            memo: serde_json::Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn parse_relative_date(date: &str, now: i64) -> i64 {
    let Some(matches) = RELATIVE_DATE_RE
        .as_ref()
        .and_then(|re| re.captures(date.trim()))
    else {
        return 0;
    };
    let Some(amount) = matches.get(1).and_then(|m| m.as_str().parse::<i64>().ok()) else {
        return 0;
    };
    let unit_millis = match matches.get(2).map(|m| m.as_str()) {
        Some("second") => 1_000,
        Some("minute") => 60_000,
        Some("hour") => 3_600_000,
        Some("day") => 86_400_000,
        Some("week") => 604_800_000,
        Some("month") => 2_592_000_000,
        Some("year") => 31_536_000_000,
        _ => return 0,
    };
    now - amount.saturating_mul(unit_millis)
}

fn chapter_number(name: &str) -> f64 {
    CHAPTER_NUMBER_RE
        .as_ref()
        .and_then(|re| re.captures(name))
        .and_then(|matches| matches.get(1))
        .and_then(|m| m.as_str().parse::<f64>().ok())
        .unwrap_or(-1.0)
}

fn search_url(query: &str, page: i32) -> String {
    let mut url = format!("{BASE_URL}/?s={}", encode_query_value(query));
    if page > 1 {
        url.push_str("&spage=");
        url.push_str(&page.to_string());
    }
    url
}

fn encode_query_value(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b' ' => out.push('+'),
            b'"' | b'\'' | b'<' | b'>' | b'#' | b'%' | 0..=0x1f | 0x7f..=0xff => {
                push_percent(&mut out, byte);
            }
            _ => out.push(char::from(byte)),
        }
    }
    out
}

fn push_percent(out: &mut String, byte: u8) {
    out.push('%');
    out.push(char::from_digit(u32::from(byte >> 4), 16).unwrap_or('0'));
    out.push(char::from_digit(u32::from(byte & 0x0f), 16).unwrap_or('0'));
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(sel) = Selector::parse("base[href]")
        && let Some(base_el) = doc.select(&sel).next()
        && let Some(href) = base_el.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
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

#[async_trait]
impl Source for RawDEX {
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_browse_page(format!("{BASE_URL}/manga/page/{page}/?m_orderby=views"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_browse_page(format!("{BASE_URL}/manga/page/{page}/?m_orderby=latest"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.fetch_browse_page(search_url(query, page)).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self
            .get_doc(format!("{BASE_URL}{}", manga.url), true)
            .await?;
        let mut details = parse_manga_details(&doc, &base)?;
        details.initialized = true;
        let chapters = parse_chapter_list(&doc, &base, (self.now)())?;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self
            .get_doc(format!("{BASE_URL}{}", chapter.url), true)
            .await?;
        let sel = selector(".rdx-reader-page img")?;
        let pages: Vec<Page> = doc
            .select(&sel)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, img, "src")),
                music_key: None,
            })
            .collect();
        if pages.is_empty() {
            return Err(SourceError::Other("No pages found".to_owned()));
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
        let url = self.image_url(page).await?;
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

    const NOW: i64 = 1_796_550_813_775;

    #[test]
    fn relative_dates_are_subtracted_from_now() {
        assert_eq!(parse_relative_date("7 days ago", NOW), NOW - 604_800_000);
        assert_eq!(parse_relative_date("1 day ago", NOW), NOW - 86_400_000);
        assert_eq!(
            parse_relative_date(" 2 weeks ago ", NOW),
            NOW - 1_209_600_000
        );
        assert_eq!(parse_relative_date("3 hours ago", NOW), NOW - 10_800_000);
        assert_eq!(
            parse_relative_date("10 months ago", NOW),
            NOW - 25_920_000_000
        );
        assert_eq!(parse_relative_date("yesterday", NOW), 0);
        assert_eq!(parse_relative_date("5 fortnights ago", NOW), 0);
    }

    #[test]
    fn chapter_numbers_use_the_first_number_in_the_name() {
        assert_eq!(chapter_number("Chapter 157"), 157.0);
        assert_eq!(chapter_number("Chapter 124.5"), 124.5);
        assert_eq!(chapter_number("Chapter 09"), 9.0);
        assert_eq!(chapter_number("Prologue"), -1.0);
    }

    #[test]
    fn search_urls_follow_okhttp_query_encoding() {
        assert_eq!(search_url("love", 1), "https://rawdex.net/?s=love");
        assert_eq!(search_url("love", 2), "https://rawdex.net/?s=love&spage=2");
        assert_eq!(search_url("a b/c\"d", 1), "https://rawdex.net/?s=a+b/c%22d");
    }

    #[test]
    fn strip_domain_keeps_path_query_and_fragment() {
        assert_eq!(
            strip_domain("https://rawdex.net/manga/lustful-games-b60d532c/"),
            "/manga/lustful-games-b60d532c/"
        );
        assert_eq!(strip_domain("not a url"), "not a url");
    }
}
