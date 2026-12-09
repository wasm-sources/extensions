#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://global.toomics.com";
const SOURCE_NAME: &str = "Toomics (Only free chapters)";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";

static UNICODE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\\u([0-9A-Fa-f]{4})|\\U([0-9A-Fa-f]{8})").ok());
static ESCAPE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(\\n)|(\\r)|(\\)").ok());

const MONTHS_EN: &[&str] = &[
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const MONTHS_ES: &[&str] = &[
    "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic",
];
const MONTHS_IT: &[&str] = &[
    "gen", "feb", "mar", "apr", "mag", "giu", "lug", "ago", "set", "ott", "nov", "dic",
];
const MONTHS_DE: &[&str] = &[
    "jan.", "feb.", "märz", "apr.", "mai", "juni", "juli", "aug.", "sept.", "okt.", "nov.", "dez.",
];
const MONTHS_PT: &[&str] = &[
    "jan.", "fev.", "mar.", "abr.", "mai.", "jun.", "jul.", "ago.", "set.", "out.", "nov.", "dez.",
];

#[derive(Deserialize)]
struct SearchDto {
    webtoon: SearchHtml,
}

#[derive(Deserialize)]
struct SearchHtml {
    #[serde(rename = "sHtml")]
    html: String,
}

const SOURCE_IDS: &[(&str, i64)] = &[
    ("de", 4_230_797_637_510_582_729),
    ("en", 7_004_582_542_854_505_662),
    ("es", 4_863_693_274_136_077_953),
    ("es-419", 7_362_369_816_539_610_504),
    ("fr", 2_289_891_939_341_407_590),
    ("it", 7_652_402_685_655_897_221),
    ("pt-BR", 4_488_498_756_724_948_818),
    ("zh-Hans", 2_191_753_978_421_234_924),
    ("zh-Hant", 371_640_888_113_435_809),
];

pub struct ToomicsGlobal {
    info: SourceInfo,
    net: Net,
}

impl ToomicsGlobal {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = SOURCE_IDS
            .iter()
            .find(|(code, _)| *code == lang)
            .map_or(371_640_888_113_435_809, |(_, id)| *id);
        Self {
            info: SourceInfo {
                id,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn site_lang(&self) -> &str {
        match self.info.lang.as_str() {
            "zh-Hans" => "sc",
            "zh-Hant" => "tc",
            "es-419" => "mx",
            "pt-BR" => "por",
            other => other,
        }
    }

    fn request(&self, url: &str) -> Request {
        Request::get(url)
            .header("Referer", format!("{BASE_URL}/{}", self.site_lang()))
            .header("User-Agent", USER_AGENT)
    }

    async fn get(&self, url: &str) -> Result<Response, SourceError> {
        self.net.send(self.request(url)).await?.success()
    }

    async fn manga_list(&self, path: &str) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/{}/webtoon/{path}", self.site_lang());
        let response = self.get(&url).await?;
        let doc = Html::parse_document(&response.text());
        let base = page_base(&response)?;
        Ok(MangasPage {
            mangas: parse_manga_list(&doc, &base)?,
            has_next_page: false,
        })
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url).await?.into_fetched())
    }
}

#[async_trait]
impl Source for ToomicsGlobal {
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
        self.manga_list("ranking").await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list("new_comics").await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/{}/webtoon/ajax_search", self.site_lang());
        let body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("toonData", query)
            .finish();
        let request = Request::post(url, body.into_bytes())
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("X-Requested-With", "XMLHttpRequest")
            .header("Referer", format!("{BASE_URL}/{}", self.site_lang()))
            .header("User-Agent", USER_AGENT);
        let response = self.net.send(request).await?.success()?;
        let dto: SearchDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let html = clear_html(&dto.webtoon.html);
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        let doc = Html::parse_fragment(&html);
        Ok(MangasPage {
            mangas: parse_search_results(&doc, &base, self.site_lang())?,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}{}", manga.url);
        let response = self.get(&url).await?;
        let doc = Html::parse_document(&response.text());
        let header = detail_header(&doc)?;
        let title = first_in(header, "h2")
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("Could not find manga title".to_owned()))?;
        manga.title = Some(title);
        let creators: Vec<String> = select_text(header, "a[href*='searchtype=author']");
        if let (Some(artist), Some(author)) = (creators.first(), creators.last()) {
            manga.artist = Some(artist.clone());
            manga.author = Some(author.clone());
        }
        let genres: Vec<String> = first_in(header, "h2 + div li:nth-child(2)")
            .map(jsoup_text)
            .map_or_else(Vec::new, |text| {
                text.split('·').map(|part| part.trim().to_owned()).collect()
            });
        let tags = attribute_values(header, "a[data-tag-name]", "data-tag-name");
        manga.genre = join_distinct(genres.into_iter().chain(tags));
        manga.description = first_in(header, ".break-noraml.text-xs").map(jsoup_text);
        manga.thumbnail_url = first(&doc, "head meta[property='og:image']")
            .and_then(|meta| meta.attr("content"))
            .map(str::to_owned);
        manga.initialized = true;
        let mut chapters = parse_chapter_list(&doc, &self.info.lang)?;
        chapters.reverse();
        Ok(MangaUpdate { manga, chapters })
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
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{BASE_URL}{}", chapter.url);
        let mut response = self.get(&url).await?;
        if has_element(
            &Html::parse_document(&response.text()),
            "div.section_age_verif",
        ) {
            let display = format!(
                "{BASE_URL}/{}/index/set_display/?display=A&return=%2F{}",
                self.site_lang(),
                self.site_lang()
            );
            self.get(&display).await?;
            response = self.get(&url).await?;
            if has_element(
                &Html::parse_document(&response.text()),
                "div.section_age_verif",
            ) {
                return Err(SourceError::Other("Verify age via WebView".to_owned()));
            }
        }
        let doc = Html::parse_document(&response.text());
        let page_url = first(&doc, "head meta[property='og:url']")
            .and_then(|meta| meta.attr("content"))
            .unwrap_or_default()
            .to_owned();
        let sel = selector("div[id^=load_image_] img")?;
        Ok(doc
            .select(&sel)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: page_url.clone(),
                image_url: image.attr("data-src").map(str::to_owned),
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let request = Request::get(&url)
            .header("Referer", page.url.clone())
            .header("User-Agent", USER_AGENT);
        let fetched = self.net.send(request).await?.success()?.into_fetched();
        if let Some(sender) = progress {
            let _ = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn first_in<'a>(root: ElementRef<'a>, css: &str) -> Option<ElementRef<'a>> {
    let sel = selector(css).ok()?;
    root.select(&sel).next()
}

fn first<'a>(doc: &'a Html, css: &str) -> Option<ElementRef<'a>> {
    let sel = selector(css).ok()?;
    doc.select(&sel).next()
}

fn select_text(root: ElementRef<'_>, css: &str) -> Vec<String> {
    let Ok(sel) = Selector::parse(css) else {
        return Vec::new();
    };
    root.select(&sel).map(jsoup_text).collect()
}

fn attribute_values(root: ElementRef<'_>, css: &str, attr: &str) -> Vec<String> {
    let Ok(sel) = Selector::parse(css) else {
        return Vec::new();
    };
    root.select(&sel)
        .filter_map(|element| element.attr(attr).map(str::to_owned))
        .collect()
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    use scraper::Node;
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(tag) if tag.name() == "br" => Some(" "),
            _ => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn page_base(response: &Response) -> Result<Url, SourceError> {
    Url::parse(&response.url)
        .map_err(|error| SourceError::Other(format!("invalid url {}: {error}", response.url)))
}

fn parse_manga_list(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let cards = selector("li div.visual a")?;
    let images = selector("img")?;
    let titles = selector("h4[class$=title]")?;
    let mut mangas = Vec::new();
    for card in doc.select(&cards) {
        if card.select(&images).next().is_none() {
            continue;
        }
        let Some(title_element) = card.select(&titles).next() else {
            continue;
        };
        let thumbnail = card.select(&images).next().and_then(|image| {
            image
                .attr("data-original")
                .or_else(|| image.attr("src"))
                .map(str::to_owned)
        });
        let href = abs_url(base, card, "href");
        let Some(path) = href.strip_prefix(BASE_URL) else {
            continue;
        };
        mangas.push(SManga {
            url: format!("{path}/search/Y"),
            title: Some(own_text(title_element)),
            thumbnail_url: thumbnail,
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn parse_search_results(
    doc: &Html,
    base: &Url,
    site_lang: &str,
) -> Result<Vec<SManga>, SourceError> {
    let items = selector("#search-list-items li")?;
    let strongs = selector("strong")?;
    let anchors = selector("a.relative")?;
    let images = selector("img")?;
    let mut mangas = Vec::new();
    for item in doc.select(&items) {
        let Some(title) = item.select(&strongs).next().map(jsoup_text) else {
            continue;
        };
        let Some(anchor) = item.select(&anchors).next() else {
            continue;
        };
        let thumbnail = item
            .select(&images)
            .next()
            .map(|image| abs_url(base, image, "src"));
        let href = anchor.attr("href").unwrap_or_default();
        let href = href
            .split_once("Base.setFamilyMode('N', '")
            .map_or(href, |(_, rest)| rest);
        let href = href.split('\'').next().unwrap_or(href);
        let decoded = percent_decode(href);
        let full = if decoded.to_lowercase().contains(&BASE_URL.to_lowercase()) {
            decoded
        } else {
            format!("{BASE_URL}{decoded}")
        };
        let Ok(url) = Url::parse(&full) else {
            continue;
        };
        let Some(toon) = url
            .query_pairs()
            .find(|(key, _)| key == "toon")
            .map(|(_, value)| value.into_owned())
        else {
            continue;
        };
        mangas.push(SManga {
            url: format!("/{site_lang}/webtoon/episode/toon/{toon}/search/Y"),
            title: Some(title),
            thumbnail_url: thumbnail,
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn detail_header(doc: &Html) -> Result<ElementRef<'_>, SourceError> {
    let sections = selector("#glo_contents section.relative")?;
    let image = selector("img[src*=thumb]")?;
    doc.select(&sections)
        .find(|section| section.select(&image).next().is_some())
        .ok_or_else(|| SourceError::Other("Could not find manga details header".to_owned()))
}

fn parse_chapter_list(doc: &Html, lang: &str) -> Result<Vec<SChapter>, SourceError> {
    let items = selector("li.normal_ep")?;
    let free = selector(".coin-type1")?;
    let reread = selector(".coin-type6")?;
    let numbers = selector("div.cell-num")?;
    let titles = selector("div.cell-title strong")?;
    let links = selector("a")?;
    let times = selector("div.cell-time time")?;
    let mut chapters = Vec::new();
    for item in doc.select(&items) {
        if item.select(&free).next().is_none() && item.select(&reread).next().is_none() {
            continue;
        }
        let number = item
            .select(&numbers)
            .next()
            .map_or_else(String::new, jsoup_text);
        let number_text = if number.is_empty() {
            String::new()
        } else {
            format!("{number} - ")
        };
        let title = item
            .select(&titles)
            .next()
            .map_or_else(String::new, own_text);
        let Some(link) = item
            .select(&links)
            .next()
            .and_then(|link| link.attr("onclick"))
        else {
            continue;
        };
        let url = link.split_once("href='").map_or(link, |(_, rest)| rest);
        let url = url.split('\'').next().unwrap_or(url).to_owned();
        let date_text = item
            .select(&times)
            .next()
            .map_or_else(String::new, jsoup_text);
        chapters.push(SChapter {
            url,
            name: format!("{number_text}{title}"),
            chapter_number: number.parse::<f32>().unwrap_or(-1.0),
            date_upload: parse_date(lang, &date_text),
            scanlator: Some("Toomics".to_owned()),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn has_element(doc: &Html, css: &str) -> bool {
    let Ok(sel) = Selector::parse(css) else {
        return false;
    };
    doc.select(&sel).next().is_some()
}

fn join_distinct(values: impl Iterator<Item = String>) -> Option<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for value in values {
        let trimmed = value.trim();
        if trimmed.is_empty() || !seen.insert(trimmed.to_owned()) {
            continue;
        }
        out.push(trimmed.to_owned());
    }
    (!out.is_empty()).then(|| out.join(", "))
}

fn clear_html(html: &str) -> String {
    let unicode = UNICODE_RE.as_ref().map_or_else(
        || html.to_owned(),
        |pattern| {
            pattern
                .replace_all(html, |captures: &regex::Captures<'_>| {
                    let hex = captures
                        .get(1)
                        .or_else(|| captures.get(2))
                        .map_or("", |value| value.as_str());
                    u32::from_str_radix(hex, 16)
                        .ok()
                        .and_then(char::from_u32)
                        .map_or_else(String::new, |c| c.to_string())
                })
                .into_owned()
        },
    );
    let Some(pattern) = ESCAPE_RE.as_ref() else {
        return unicode;
    };
    pattern.replace_all(&unicode, "").into_owned()
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = &value[index + 1..index + 3];
                if let Ok(decoded) = u8::from_str_radix(hex, 16) {
                    out.push(decoded);
                    index += 3;
                } else {
                    out.push(b'%');
                    index += 1;
                }
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_date(lang: &str, text: &str) -> i64 {
    let Some((year, month, day)) = date_parts(lang, text.trim()) else {
        return 0;
    };
    Local
        .with_ymd_and_hms(year, month, day, 0, 0, 0)
        .earliest()
        .map_or(0, |time| time.timestamp_millis())
}

fn date_parts(lang: &str, text: &str) -> Option<(i32, u32, u32)> {
    match lang {
        "zh-Hans" | "zh-Hant" => numeric_date(text),
        "de" => day_dot_month_year(text, MONTHS_DE),
        "fr" => day_month_dot_year(text, MONTHS_EN),
        "pt-BR" => day_de_month_de_year(text, MONTHS_PT),
        "es" | "es-419" => day_month_comma_year(text, MONTHS_ES),
        "it" => day_month_comma_year(text, MONTHS_IT),
        _ => month_day_comma_year(text, MONTHS_EN),
    }
}

fn numeric_date(text: &str) -> Option<(i32, u32, u32)> {
    let mut parts = text.split('.');
    let year = parts.next()?.parse::<i32>().ok()?;
    let month = parts.next()?.parse::<u32>().ok()?;
    let day = parts.next()?.parse::<u32>().ok()?;
    validate(year, month, day)
}

fn month_number(name: &str, months: &[&str]) -> Option<u32> {
    let lower = name.to_lowercase();
    let index = months.iter().position(|month| *month == lower)?;
    u32::try_from(index + 1).ok()
}

fn day_month_comma_year(text: &str, months: &[&str]) -> Option<(i32, u32, u32)> {
    let (left, year) = text.split_once(", ")?;
    let (day, month) = left.split_once(' ')?;
    validate(
        year.parse().ok()?,
        month_number(month, months)?,
        day.parse().ok()?,
    )
}

fn month_day_comma_year(text: &str, months: &[&str]) -> Option<(i32, u32, u32)> {
    let (left, year) = text.split_once(", ")?;
    let (month, day) = left.split_once(' ')?;
    validate(
        year.parse().ok()?,
        month_number(month, months)?,
        day.parse().ok()?,
    )
}

fn day_dot_month_year(text: &str, months: &[&str]) -> Option<(i32, u32, u32)> {
    let (day, rest) = text.split_once(' ')?;
    let (month, year) = rest.split_once(' ')?;
    validate(
        year.parse().ok()?,
        month_number(month, months)?,
        day.strip_suffix('.')?.parse().ok()?,
    )
}

fn day_month_dot_year(text: &str, months: &[&str]) -> Option<(i32, u32, u32)> {
    let (day, rest) = text.split_once(' ')?;
    let (month, year) = rest.rsplit_once(' ')?;
    validate(
        year.parse().ok()?,
        month_number(month.strip_suffix('.')?, months)?,
        day.parse().ok()?,
    )
}

fn day_de_month_de_year(text: &str, months: &[&str]) -> Option<(i32, u32, u32)> {
    let parts: Vec<&str> = text.split_whitespace().collect();
    if parts.len() != 5 || parts[1] != "de" || parts[3] != "de" {
        return None;
    }
    validate(
        parts[4].parse().ok()?,
        month_number(parts[2], months)?,
        parts[0].parse().ok()?,
    )
}

fn validate(year: i32, month: u32, day: u32) -> Option<(i32, u32, u32)> {
    NaiveDate::from_ymd_opt(year, month, day)?;
    Some((year, month, day))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local_midnight(year: i32, month: u32, day: u32) -> i64 {
        Local
            .with_ymd_and_hms(year, month, day, 0, 0, 0)
            .earliest()
            .map_or(0, |time| time.timestamp_millis())
    }

    #[test]
    fn each_language_parses_its_pattern() {
        assert_eq!(
            parse_date("en", "Jun 30, 2018"),
            local_midnight(2018, 6, 30)
        );
        assert_eq!(
            parse_date("es", "27 Dic, 2019"),
            local_midnight(2019, 12, 27)
        );
        assert_eq!(
            parse_date("it", "23 Feb, 2026"),
            local_midnight(2026, 2, 23)
        );
        assert_eq!(
            parse_date("zh-Hans", "2023.03.28"),
            local_midnight(2023, 3, 28)
        );
    }

    #[test]
    fn patterns_with_unmatched_month_names_fall_back_to_zero() {
        assert_eq!(parse_date("de", "9. Jul 2025"), 0);
        assert_eq!(parse_date("fr", "5 Sept. 2019"), 0);
        assert_eq!(parse_date("pt-BR", "4 de Jan de 2020"), 0);
        assert_eq!(parse_date("en", "nonsense"), 0);
    }

    #[test]
    fn german_and_french_dates_parse_with_their_own_months() {
        assert_eq!(parse_date("de", "9. Juli 2025"), local_midnight(2025, 7, 9));
        assert_eq!(parse_date("fr", "5 Sep. 2019"), local_midnight(2019, 9, 5));
        assert_eq!(
            parse_date("pt-BR", "4 de jan. de 2020"),
            local_midnight(2020, 1, 4)
        );
    }

    #[test]
    fn text_is_normalized_and_own_text_skips_children() {
        let doc = Html::parse_fragment(r#"<h4 class="title">A <span>x</span> B</h4>"#);
        let sel = selector("h4").expect("selector");
        let element = doc.select(&sel).next().expect("element");
        assert_eq!(jsoup_text(element), "A x B");
        assert_eq!(own_text(element), "A B");
    }

    #[test]
    fn escapes_are_cleared_from_the_search_html() {
        assert_eq!(clear_html(r"a\nb\u0041c\d"), "abAcd");
    }
}
