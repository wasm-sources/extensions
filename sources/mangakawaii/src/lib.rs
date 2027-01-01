#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{Days, Duration, Local, Months, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.mangakawaii.fr";
const SOURCE_ID: i64 = 1_384_625_280_015_637_699;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

static RELATIVE_DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"il y a (\d+)\s*([a-zéû.]+)").ok());
static CHAPTER_NUMBER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"Ch\.\s*(\d+)").ok());
static IMAGES_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#""imgs":\s*\[(.*?)]"#).ok());

pub struct MangaKawaii {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl MangaKawaii {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Mangakawaii".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Mangakawaii ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn get_document(&self, url: String) -> Result<(Url, Html), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok((
            response_url(&response)?,
            Html::parse_document(&response.text()),
        ))
    }

    async fn listing(&self, url: String, page: i32) -> Result<MangasPage, SourceError> {
        let (base, doc) = self.get_document(url).await?;
        Ok(MangasPage {
            mangas: parse_cards(&doc, &base)?,
            has_next_page: has_next_page(&doc, page)?,
        })
    }

    async fn get_manga_by_url(&self, url: &Url) -> Option<SManga> {
        self.lookup_manga(url).await.ok().flatten()
    }

    async fn lookup_manga(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, |segments| {
            segments.filter(|segment| !segment.is_empty()).collect()
        });
        if segments.first() != Some(&"manga") || segments.len() < 2 {
            return Ok(None);
        }
        let manga = SManga {
            url: format!("/manga/{}", *segments.get(1).ok_or(SourceError::NotFound)?),
            ..SManga::default()
        };
        let (base, doc) = self
            .get_document(format!("{BASE_URL}{}", manga.url))
            .await?;
        Ok(Some(parse_details(&doc, &base, &manga)?))
    }
}

fn response_url(response: &Response) -> Result<Url, SourceError> {
    Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn select<'a>(doc: &'a Html, css: &str) -> Result<Vec<ElementRef<'a>>, SourceError> {
    Ok(doc.select(&parse_selector(css)?).collect())
}

fn first<'a>(doc: &'a Html, css: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    Ok(doc.select(&parse_selector(css)?).next())
}

fn normalize(text: &str) -> String {
    text.split(|character: char| character.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    normalize(&el.text().collect::<String>())
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    let Some(value) = el
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return String::new();
    };
    if Url::parse(value).is_ok_and(|url| url.has_host()) {
        return value.to_owned();
    }
    base.join(value)
        .map_or_else(|_| String::new(), String::from)
}

fn without_domain(url: &str) -> String {
    let Ok(parsed) = Url::parse(url) else {
        return url.to_owned();
    };
    let segments: Vec<String> = parsed.path_segments().map_or_else(Vec::new, |segments| {
        segments
            .map(|segment| percent_decode_str(segment).decode_utf8_lossy().into_owned())
            .collect()
    });
    format!("/{}", segments.join("/"))
}

fn encode_query(value: &str) -> String {
    utf8_percent_encode(value, OKHTTP_QUERY_SET).to_string()
}

fn parse_cards(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let mut mangas = Vec::new();
    for card in select(doc, "a.mk-card[href*='/manga/']")? {
        let img = card.select(&parse_selector("img")?).next();
        let title = card
            .select(&parse_selector("p.mk-display")?)
            .next()
            .map(jsoup_text)
            .or_else(|| img.and_then(|img| img.attr("alt").map(str::to_owned)));
        let Some(title) = title.filter(|title| !title.trim().is_empty()) else {
            continue;
        };
        let thumbnail_url = img
            .map(|img| abs_url(base, img, "src"))
            .filter(|src| !src.is_empty());
        mangas.push(SManga {
            url: without_domain(&abs_url(base, card, "href")),
            title: Some(title),
            thumbnail_url,
            status: 0,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn has_next_page(doc: &Html, page: i32) -> Result<bool, SourceError> {
    let next = page.saturating_add(1);
    let pattern = format!(r"[?&]page={next}(?:[&#]|$)");
    let Ok(regex) = Regex::new(&pattern) else {
        return Ok(false);
    };
    Ok(select(doc, "nav[aria-label='Pagination'] a[href]")?
        .iter()
        .any(|anchor| anchor.attr("href").is_some_and(|href| regex.is_match(href))))
}

fn authors_and_artists(doc: &Html) -> Result<(Vec<String>, Vec<String>), SourceError> {
    let nib_selector = parse_selector("i.fa-pen-nib")?;
    let Some(paragraph) = select(doc, "p")?
        .into_iter()
        .find(|paragraph| paragraph.select(&nib_selector).next().is_some())
    else {
        return Ok((Vec::new(), Vec::new()));
    };
    let mut authors = Vec::new();
    let mut artists = Vec::new();
    let mut in_artists = false;
    for child in paragraph.children().filter_map(ElementRef::wrap) {
        let name = child.value().name();
        if name == "i"
            && child
                .value()
                .has_class("fa-paintbrush", scraper::CaseSensitivity::CaseSensitive)
        {
            in_artists = true;
        } else if name == "a" {
            let target = if in_artists {
                &mut artists
            } else {
                &mut authors
            };
            let text = jsoup_text(child);
            if !target.contains(&text) {
                target.push(text);
            }
        }
    }
    Ok((authors, artists))
}

fn parse_details(doc: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
    let title = first(doc, "h1")?
        .map(jsoup_text)
        .filter(|title| !title.is_empty())
        .or_else(|| manga.title.clone());
    let thumbnail_url = first(doc, "img.shadow-2xl")?
        .map(|img| abs_url(base, img, "src"))
        .filter(|src| !src.is_empty());
    let mut description = first(doc, "[x-ref='desc']")?.map(jsoup_text);
    let (authors, artists) = authors_and_artists(doc)?;
    let genre = {
        let mut genres: Vec<String> = Vec::new();
        for anchor in select(doc, "a[href*='genres']")? {
            let text = jsoup_text(anchor);
            if !genres.contains(&text) {
                genres.push(text);
            }
        }
        (!genres.is_empty()).then(|| genres.join(", "))
    };
    let info = select(doc, "details p")?;
    let status = match info
        .first()
        .map(|paragraph| jsoup_text(*paragraph))
        .and_then(|text| {
            text.rsplit('·')
                .next()
                .map(|tail| tail.trim().to_lowercase())
        })
        .as_deref()
    {
        Some("en cours") => STATUS_ONGOING,
        Some("terminé") => STATUS_COMPLETED,
        _ => STATUS_UNKNOWN,
    };
    let alternatives = info
        .get(1)
        .map_or_else(String::new, |paragraph| jsoup_text(*paragraph));
    if !alternatives.is_empty() {
        let existing = description.take().unwrap_or_default();
        let mut combined = String::new();
        if !existing.trim().is_empty() {
            combined.push_str(&existing);
            combined.push_str("\n\n");
        }
        combined.push_str("Alternative Names: ");
        combined.push_str(&alternatives);
        description = Some(combined);
    }
    Ok(SManga {
        url: manga.url.clone(),
        title,
        thumbnail_url,
        author: (!authors.is_empty()).then(|| authors.join(", ")),
        artist: (!artists.is_empty()).then(|| artists.join(", ")),
        description,
        alt_titles: info.get(1).map(|p| jsoup_text(*p)).into_iter().collect(),
        genres: genre
            .as_deref()
            .map_or_else(Vec::new, |s| s.split(", ").map(str::to_owned).collect()),
        genre,
        status,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn parse_relative_date(text: &str, now_ms: i64) -> i64 {
    let clean = text.trim().to_lowercase();
    if clean.contains("instant") {
        return now_ms;
    }
    let Some(current) = Local.timestamp_millis_opt(now_ms).single() else {
        return 0;
    };
    let Some(captures) = RELATIVE_DATE_RE.as_ref().and_then(|re| re.captures(&clean)) else {
        return 0;
    };
    let Some(value) = captures
        .get(1)
        .and_then(|matched| matched.as_str().parse::<u32>().ok())
    else {
        return 0;
    };
    let unit = captures
        .get(2)
        .map_or("", |matched| matched.as_str())
        .trim_end_matches('.');
    let shifted = match unit {
        "s" | "sec" | "seconde" | "secondes" => {
            current.checked_sub_signed(Duration::seconds(i64::from(value)))
        }
        "min" | "minute" | "minutes" => {
            current.checked_sub_signed(Duration::minutes(i64::from(value)))
        }
        "h" | "heure" | "heures" => current.checked_sub_signed(Duration::hours(i64::from(value))),
        "j" | "jour" | "jours" => current.checked_sub_days(Days::new(u64::from(value))),
        "sem" | "semaine" | "semaines" => {
            current.checked_sub_signed(Duration::weeks(i64::from(value)))
        }
        "mois" => current.checked_sub_months(Months::new(value)),
        "an" | "ans" | "année" | "années" | "annee" | "annees" => {
            current.checked_sub_months(Months::new(value.saturating_mul(12)))
        }
        _ => return 0,
    };
    shifted.map_or(0, |date| date.timestamp_millis())
}

fn chapter_from_row(element: ElementRef<'_>, base: &Url, now_ms: i64) -> Option<SChapter> {
    let link = element.select(&parse_selector("a.ch-num").ok()?).next()?;
    let name = jsoup_text(link);
    let mut chapter = SChapter {
        url: without_domain(&abs_url(base, link, "href")),
        name,
        ..SChapter::default()
    };
    if let Some(number) = CHAPTER_NUMBER_RE
        .as_ref()
        .and_then(|re| re.captures(&chapter.name))
        .and_then(|captures| captures.get(1))
        .and_then(|matched| matched.as_str().parse::<f64>().ok())
    {
        chapter.number = Some(ext_common::metadata::chapter_number_string(number));
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "The legacy chapter number is f32"
        )]
        {
            chapter.chapter_number = number as f32;
        }
    }
    let date_text = element
        .select(&parse_selector("p").ok()?)
        .next()
        .map_or_else(String::new, jsoup_text);
    chapter.date_upload = parse_relative_date(&date_text, now_ms);
    Some(chapter)
}

fn chapter_rows(doc: &Html) -> Result<Vec<ElementRef<'_>>, SourceError> {
    select(doc, "div.ch-row")
}

fn append_chapters(
    rows: Vec<ElementRef<'_>>,
    base: &Url,
    now_ms: i64,
    chapters: &mut Vec<SChapter>,
) {
    for row in rows {
        if let Some(chapter) = chapter_from_row(row, base, now_ms) {
            chapters.push(chapter);
        }
    }
}

fn chapters_url(doc: &Html, base: &Url) -> Result<String, SourceError> {
    if let Some(element) = first(doc, "[data-url*='chapitres']")?
        && let Some(url) = element.attr("data-url").map(str::trim)
        && !url.is_empty()
    {
        return Ok(base.join(url).map_or_else(|_| url.to_owned(), String::from));
    }
    let mut url = base.clone();
    url.path_segments_mut()
        .map_err(|()| SourceError::Other("invalid manga url".to_owned()))?
        .pop_if_empty()
        .push("chapitres");
    Ok(url.to_string())
}

fn page_images(doc: &Html, base: &Url) -> Result<Vec<Page>, SourceError> {
    let mut state = first(doc, "[x-data*='imgs']")?
        .and_then(|element| element.attr("x-data").map(str::to_owned))
        .unwrap_or_default();
    loop {
        let previous = state.clone();
        state = state
            .replace("\\\\", "\\")
            .replace("\\u0022", "\"")
            .replace("\\u0026", "&")
            .replace("\\/", "/");
        if state == previous {
            break;
        }
    }
    let images = IMAGES_RE
        .as_ref()
        .and_then(|re| re.captures(&state))
        .and_then(|captures| captures.get(1))
        .map_or_else(String::new, |matched| matched.as_str().to_owned());
    let mut urls: Vec<String> = serde_json::from_str::<Vec<String>>(&format!("[{images}]"))
        .unwrap_or_default()
        .into_iter()
        .filter(|url| !url.contains("__mk_trap__"))
        .collect();
    let mut unique: Vec<String> = Vec::new();
    for url in urls.drain(..) {
        if !unique.contains(&url) {
            unique.push(url);
        }
    }
    if !unique.is_empty() {
        return Ok(unique
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            })
            .collect());
    }
    Ok(select(doc, "img[id^='pg-']")?
        .into_iter()
        .enumerate()
        .filter_map(|(index, img)| {
            let url = abs_url(base, img, "src");
            (!url.is_empty()).then(|| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            })
        })
        .collect())
}

fn web_url(query: &str) -> Option<Url> {
    Url::parse(query)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

#[async_trait]
impl Source for MangaKawaii {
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
        self.listing(format!("{BASE_URL}/mangas?sort=views&page={page}"), page)
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(
            format!("{BASE_URL}/mangas?sort=last_updated&dir=desc&page={page}"),
            page,
        )
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = web_url(query) {
            let mangas = self.get_manga_by_url(&url).await.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let url = if query.trim().is_empty() {
            format!("{BASE_URL}/mangas?page={page}")
        } else {
            format!("{BASE_URL}/recherche?q={}&page={page}", encode_query(query))
        };
        self.listing(url, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let now_ms = (self.now)();
        let (updated, mut collected, base_url) = {
            let (base, doc) = self
                .get_document(format!("{BASE_URL}{}", manga.url))
                .await?;
            let updated = parse_details(&doc, &base, &manga)?;
            let mut collected = Vec::new();
            append_chapters(chapter_rows(&doc)?, &base, now_ms, &mut collected);
            (updated, collected, chapters_url(&doc, &base)?)
        };
        let chapters = if fetch_chapters {
            let mut page = if collected.is_empty() { 1 } else { 2 };
            loop {
                let separator = if base_url.contains('?') { '&' } else { '?' };
                let url = format!("{base_url}{separator}page={page}");
                let (page_base, page_doc) = self.get_document(url).await?;
                let rows = chapter_rows(&page_doc)?;
                if rows.is_empty() {
                    break;
                }
                append_chapters(rows, &page_base, now_ms, &mut collected);
                page += 1;
            }
            collected
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated,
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
        let (base, doc) = self
            .get_document(format!("{BASE_URL}{}", chapter.url))
            .await?;
        page_images(&doc, &base)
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
    fn relative_dates_follow_the_clock() {
        let now = 1_796_572_308_577;
        assert_eq!(
            parse_relative_date("il y a 3 jours", now),
            now - 3 * 86_400_000
        );
        assert_eq!(parse_relative_date("Il y a 2 h", now), now - 2 * 3_600_000);
        assert_eq!(
            parse_relative_date("il y a 5 sem.", now),
            now - 35 * 86_400_000
        );
        assert_eq!(parse_relative_date("instant", now), now);
        assert_eq!(parse_relative_date("hier", now), 0);
    }

    #[test]
    fn chapter_numbers_come_from_the_label() {
        let number = |name: &str| {
            CHAPTER_NUMBER_RE
                .as_ref()
                .unwrap()
                .captures(name)
                .and_then(|captures| captures.get(1))
                .and_then(|matched| matched.as_str().parse::<f64>().ok())
        };
        assert_eq!(number("Ch. 538.6"), Some(538.0));
        assert_eq!(number("Ch.12"), Some(12.0));
        assert_eq!(number("Bonus"), None);
    }

    #[test]
    fn image_lists_unwrap_escaped_json() {
        let mut state = String::from(
            r#"{"imgs": [\u0022a.webp\u0022, \u0022a.webp\u0022, \u0022__mk_trap__.webp\u0022]}"#,
        );
        loop {
            let previous = state.clone();
            state = state
                .replace("\\\\", "\\")
                .replace("\\u0022", "\"")
                .replace("\\u0026", "&")
                .replace("\\/", "/");
            if state == previous {
                break;
            }
        }
        let images = IMAGES_RE
            .as_ref()
            .unwrap()
            .captures(&state)
            .and_then(|captures| captures.get(1))
            .map(|matched| matched.as_str().to_owned())
            .unwrap();
        let urls: Vec<String> = serde_json::from_str(&format!("[{images}]")).unwrap();
        assert_eq!(urls, vec!["a.webp", "a.webp", "__mk_trap__.webp"]);
    }

    #[test]
    fn domains_are_stripped_from_urls() {
        assert_eq!(
            without_domain("https://www.mangakawaii.fr/manga/solo-leveling"),
            "/manga/solo-leveling"
        );
    }
}
