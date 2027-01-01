mod filters;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::{filter_list, sort_state, url_parameters};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manhuatop.org";
const SOURCE_ID: i64 = 1_903_782_575_226_230_108;
const CHAPTERS_PER_PAGE: i32 = 30;
const MANGA_PATH: &str = "mangaPath";

static BLANK_LINES: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n{3,}").ok());

pub struct ManhuaTop {
    info: SourceInfo,
    requests: ext_common::RateLimit,
    net: Net,
    _now: Clock,
}

impl ManhuaTop {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            requests: ext_common::RateLimit::default(),
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ManhuaTop".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("ManhuaTop ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        self.requests.wait(4, 1);
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json {url}: {error}")))
    }

    async fn get_page(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((Html::parse_document(&response.text()), base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn manga_path(manga: &SManga) -> Result<String, SourceError> {
        if manga.url.starts_with('/') {
            return Ok(manga.url.clone());
        }
        manga
            .memo
            .get("path")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| SourceError::Other("missing manga path".to_owned()))
    }

    fn manga_url(manga: &SManga) -> Result<String, SourceError> {
        Ok(format!("{BASE_URL}{}", Self::manga_path(manga)?))
    }

    fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
        if chapter.url.starts_with('/') {
            return Ok(format!("{BASE_URL}{}", chapter.url));
        }
        let path = chapter
            .memo
            .get(MANGA_PATH)
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Other("missing manga path".to_owned()))?;
        Ok(format!("{BASE_URL}{path}{}/", chapter.url))
    }

    async fn fetch_chapters(&self, manga_path: &str) -> Result<Vec<SChapter>, SourceError> {
        let first = self.fetch_chapter_page(manga_path, 1).await?;
        let pages = (first.total + CHAPTERS_PER_PAGE - 1) / CHAPTERS_PER_PAGE;
        let mut items = first.items;
        for page in 2..=pages {
            let next = self.fetch_chapter_page(manga_path, page).await?;
            items.extend(next.items);
        }
        let mut chapters: Vec<SChapter> = Vec::new();
        for item in items.iter().filter(|item| item.path.is_some()) {
            let chapter = item.to_schapter(manga_path);
            if chapters.iter().any(|known| known.url == chapter.url) {
                continue;
            }
            chapters.push(chapter);
        }
        Ok(chapters)
    }

    async fn fetch_chapter_page(
        &self,
        manga_path: &str,
        page: i32,
    ) -> Result<ChaptersDto, SourceError> {
        let path = format!("{manga_path}?tab=chapters&chapter_page={page}");
        self.get_json(&reader_url("chapters", &path)).await
    }
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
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

fn text_or_null(el: ElementRef<'_>) -> Option<String> {
    let text = jsoup_text(el);
    (!text.trim().is_empty()).then_some(text)
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn encode(part: &str) -> String {
    use std::fmt::Write as _;

    let mut out = String::new();
    for byte in part.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn listing_url(page: i32, query: &str, changes: &[FilterChange]) -> Result<String, SourceError> {
    use std::fmt::Write as _;

    let keyword = query.trim();
    if keyword.chars().count() == 1 {
        return Err(SourceError::Other(
            "Search query must be at least 2 characters".to_owned(),
        ));
    }
    let mut url = BASE_URL.to_owned();
    let mut pairs: Vec<(&str, String)> = Vec::new();
    if keyword.is_empty() {
        url.push_str("/series/");
        if page > 1 {
            let _formatted = write!(url, "page/{page}/");
        }
    } else {
        let _formatted = write!(url, "/search/{}/", encode(keyword));
        if page > 1 {
            pairs.push(("page", page.to_string()));
        }
    }
    pairs.extend(url_parameters(changes, None));
    if pairs.is_empty() {
        return Ok(url);
    }
    let query: Vec<String> = pairs
        .into_iter()
        .map(|(name, value)| format!("{name}={}", encode(&value)))
        .collect();
    Ok(format!("{url}?{}", query.join("&")))
}

fn strip_origin(url: &str) -> &str {
    url.strip_prefix(BASE_URL).unwrap_or(url)
}

fn discovery_url(listing: &str) -> String {
    format!(
        "{BASE_URL}/api/discovery?path={}",
        encode(strip_origin(listing))
    )
}

fn reader_url(resource: &str, path: &str) -> String {
    format!(
        "{BASE_URL}/api/reader?resource={resource}&path={}",
        encode(path)
    )
}

#[derive(Deserialize)]
struct DiscoveryDto {
    #[serde(default)]
    items: Vec<CardDto>,
    #[serde(default, rename = "hasMore")]
    has_more: bool,
}

#[derive(Deserialize)]
struct CardDto {
    title: String,
    path: String,
    #[serde(default)]
    thumbnail: Option<String>,
    #[serde(default)]
    status: Option<String>,
}

impl CardDto {
    fn to_smanga(&self) -> SManga {
        let status = match self.status.as_deref() {
            Some("on-going") => 1,
            Some("end") => 2,
            Some("on-hold") => 6,
            Some("canceled") => 5,
            _ => 0,
        };
        SManga {
            url: self.path.clone(),
            title: Some(self.title.clone()),
            thumbnail_url: self.thumbnail.clone(),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct ChaptersDto {
    #[serde(default)]
    items: Vec<ChapterDto>,
    #[serde(default)]
    total: i32,
}

#[derive(Deserialize)]
struct ChapterDto {
    slug: String,
    title: String,
    #[serde(default)]
    extra: Option<String>,
    #[serde(default)]
    date: Option<String>,
    #[serde(default)]
    path: Option<String>,
}

impl ChapterDto {
    fn to_schapter(&self, manga_path: &str) -> SChapter {
        let mut names = vec![self.title.clone()];
        if let Some(extra) = self.extra.as_ref().filter(|extra| !extra.trim().is_empty()) {
            names.push(extra.clone());
        }
        let mut memo = Map::new();
        memo.insert(MANGA_PATH.to_owned(), Value::from(manga_path));
        SChapter {
            url: self.slug.clone(),
            name: names.join(" - "),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: parse_instant(self.date.as_deref()),
            memo,
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct ContentDto {
    #[serde(default)]
    images: Vec<ImageDto>,
}

#[derive(Deserialize)]
struct ImageDto {
    url: String,
}

fn parse_instant(text: Option<&str>) -> i64 {
    text.and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
        .map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod metadata_tests {
    use super::*;
    #[test]
    fn counts_and_votes_are_scaled_separately() {
        assert_eq!(parse_count("2,7k views"), Some(2700));
        assert_eq!(parse_count("119.111"), Some(119_111));
        assert_eq!(parse_count("no votes"), None);
        let rating = parse_rating("4.4 out of 5 from 8 votes").unwrap();
        assert_eq!(rating.score, 88);
        assert_eq!(rating.votes, Some(8));
    }
}

fn parse_rating(title: &str) -> Option<ext_common::api::MangaRating> {
    let (score, rest) = title.split_once(" out of ")?;
    let (max, votes) = rest.split_once(" from ")?;
    ext_common::metadata::rating_from_scale(
        score.parse().ok()?,
        max.parse().ok()?,
        Some(votes.split_whitespace().next()?.parse().ok()?),
    )
}
fn parse_count(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let raw = text.get(start..)?;
    let end = raw
        .find(|c: char| !c.is_ascii_digit() && c != '.' && c != ',')
        .unwrap_or(raw.len());
    let number = raw.get(..end)?;
    let suffix = raw
        .get(end..)?
        .trim_start()
        .split(|c: char| !c.is_alphanumeric())
        .next()?;
    let multiplier = match suffix.to_ascii_uppercase().as_str() {
        "K" => 1e3,
        "M" => 1e6,
        "B" => 1e9,
        _ => return number.replace([',', '.'], "").parse().ok(),
    };
    let value = (number.replace(',', ".").parse::<f64>().ok()? * multiplier).round();
    value.to_string().parse().ok()
}
fn metadata(doc: &Html, name: &str) -> Result<Vec<String>, SourceError> {
    let term_sel = parse_selector(".metadata-list dt")?;
    let link_sel = parse_selector("dd a")?;
    let mut values = Vec::new();
    for term in doc.select(&term_sel) {
        if own_text(term) != name {
            continue;
        }
        let Some(value) = term.next_siblings().find_map(ElementRef::wrap) else {
            continue;
        };
        if value.value().name() != "dd" {
            continue;
        }
        for link in value.select(&link_sel) {
            let text = jsoup_text(link);
            if text != "Updating" {
                values.push(text);
            }
        }
    }
    Ok(values)
}

fn distinct_lowercase(values: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for value in values {
        if out
            .iter()
            .any(|known| known.to_lowercase() == value.to_lowercase())
        {
            continue;
        }
        out.push(value);
    }
    out
}

fn synopsis_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    let joined = raw.lines().map(str::trim).collect::<Vec<_>>().join("\n");
    let collapsed = BLANK_LINES.as_ref().map_or_else(
        || joined.clone(),
        |regex| regex.replace_all(&joined, "\n\n").into_owned(),
    );
    collapsed.trim().to_owned()
}

fn description(
    doc: &Html,
    rating_sel: &Selector,
    views_sel: &Selector,
    synopsis_sel: &Selector,
    alt_sel: &Selector,
) -> Result<String, SourceError> {
    let mut info = Vec::new();
    if let Some(rating) = doc.select(rating_sel).next().and_then(text_or_null) {
        info.push(format!("★ {rating}"));
    }
    info.extend(doc.select(views_sel).next().and_then(text_or_null));
    info.extend(metadata(doc, "Release")?.into_iter().next());
    let info = info.join(" · ");
    let synopsis = doc
        .select(synopsis_sel)
        .next()
        .map(synopsis_text)
        .filter(|text| !text.is_empty());
    let alt_titles = doc
        .select(alt_sel)
        .next()
        .and_then(text_or_null)
        .map(|text| {
            let lines = text
                .split(" / ")
                .map(|name| format!("- {name}"))
                .collect::<Vec<_>>()
                .join("\n");
            format!("**Alternative titles:**\n{lines}")
        });
    let parts: Vec<String> = [Some(info), synopsis, alt_titles]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect();
    let description = parts.join("\n\n");
    Ok(description)
}
fn parse_details(manga: &SManga, doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title_sel = parse_selector("h1#manga-title")?;
    let cover_sel = parse_selector(".detail-cover img")?;
    let genre_sel = parse_selector(".genre-chips a, .tags-chips a")?;
    let status_sel = parse_selector(".detail-stats .status-badge")?;
    let rating_sel = parse_selector(".detail-stats .card-rating")?;
    let views_sel = parse_selector(".detail-stats span[title$=\"views\"]")?;
    let synopsis_sel = parse_selector(".rich-content.synopsis")?;
    let alt_sel = parse_selector("p.alternative-title")?;

    let title = doc
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let thumbnail_url = doc
        .select(&cover_sel)
        .next()
        .map(|img| abs_url(base, img, "src"));
    let author = metadata(doc, "Author")?;
    let artist = metadata(doc, "Artist")?;
    let mut genre_source = metadata(doc, "Type")?;
    genre_source.extend(doc.select(&genre_sel).map(jsoup_text));
    let genre = distinct_lowercase(genre_source);
    let status = match doc
        .select(&status_sel)
        .next()
        .map(|badge| jsoup_text(badge).to_lowercase())
        .as_deref()
    {
        Some("ongoing") => 1,
        Some("completed") => 2,
        Some("on hold") => 6,
        Some("canceled") => 5,
        _ => 0,
    };
    let description = description(doc, &rating_sel, &views_sel, &synopsis_sel, &alt_sel)?;
    Ok(SManga {
        url: manga.url.clone(),
        title: Some(title),
        thumbnail_url,
        artist: (!artist.is_empty()).then(|| artist.join(", ")),
        author: (!author.is_empty()).then(|| author.join(", ")),
        original_language: metadata(doc, "Type")?
            .first()
            .map(String::as_str)
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned),
        extra_info: [("Release", metadata(doc, "Release")?.into_iter().next())]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|v| !v.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.into(),
                        value,
                    })
            })
            .collect(),
        alt_titles: doc
            .select(&alt_sel)
            .next()
            .and_then(text_or_null)
            .map_or_else(Vec::new, |t| t.split(" / ").map(str::to_owned).collect()),
        rating: doc
            .select(&rating_sel)
            .next()
            .and_then(|e| e.attr("title"))
            .and_then(parse_rating),
        stats: ext_common::api::MangaStats {
            views: doc
                .select(&views_sel)
                .next()
                .and_then(text_or_null)
                .as_deref()
                .and_then(parse_count),
            ..Default::default()
        },
        description: (!description.is_empty()).then_some(description),
        genre: (!genre.is_empty()).then(|| genre.join(", ")),
        status,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

#[async_trait]
impl Source for ManhuaTop {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list(0))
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
        let changes = [FilterChange {
            position: 0,
            select_state: Some(sort_state("trending-week")),
            ..FilterChange::default()
        }];
        let listing = listing_url(page, "", &changes)?;
        let discovery: DiscoveryDto = self.get_json(&discovery_url(&listing)).await?;
        Ok(MangasPage {
            mangas: discovery.items.iter().map(CardDto::to_smanga).collect(),
            has_next_page: discovery.has_more,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let changes = [FilterChange {
            position: 0,
            select_state: Some(sort_state("latest_update")),
            ..FilterChange::default()
        }];
        let listing = listing_url(page, "", &changes)?;
        let discovery: DiscoveryDto = self.get_json(&discovery_url(&listing)).await?;
        Ok(MangasPage {
            mangas: discovery.items.iter().map(CardDto::to_smanga).collect(),
            has_next_page: discovery.has_more,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let listing = listing_url(page, query, filters)?;
        let discovery: DiscoveryDto = self.get_json(&discovery_url(&listing)).await?;
        Ok(MangasPage {
            mangas: discovery.items.iter().map(CardDto::to_smanga).collect(),
            has_next_page: discovery.has_more,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let path = Self::manga_path(&manga)?;
        let details = if fetch_details {
            let (doc, base) = self.get_page(format!("{BASE_URL}{path}")).await?;
            parse_details(&manga, &doc, &base)?
        } else {
            manga.clone()
        };
        let updated = if fetch_chapters {
            self.fetch_chapters(&path).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: updated,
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
            .map(|chapter| Self::chapter_url(chapter).map(Some))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = Url::parse(&Self::chapter_url(chapter)?)
            .map_err(|error| SourceError::Other(format!("invalid chapter url: {error}")))?;
        let content: ContentDto = self
            .get_json(&reader_url("content", chapter_url.path()))
            .await?;
        Ok(content
            .images
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image.url.clone()),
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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

    #[test]
    fn info_matches_the_extension() {
        let source = ManhuaTop::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.info().id, SOURCE_ID);
        assert_eq!(source.info().display_name, "ManhuaTop (EN)");
    }

    #[test]
    fn listing_urls_follow_the_original() {
        let trending = [FilterChange {
            position: 0,
            select_state: Some(6),
            ..FilterChange::default()
        }];
        assert_eq!(
            discovery_url(&listing_url(1, "", &trending).unwrap()),
            "https://manhuatop.org/api/discovery?path=%2Fseries%2F%3Fsort%3Dtrending-week"
        );
        assert_eq!(
            discovery_url(&listing_url(2, "", &trending).unwrap()),
            "https://manhuatop.org/api/discovery?path=%2Fseries%2Fpage%2F2%2F%3Fsort%3Dtrending-week"
        );
        assert_eq!(
            discovery_url(&listing_url(2, "love", &[]).unwrap()),
            "https://manhuatop.org/api/discovery?path=%2Fsearch%2Flove%2F%3Fpage%3D2"
        );
    }

    #[test]
    fn single_character_searches_are_rejected() {
        assert!(listing_url(1, "a", &[]).is_err());
        assert!(listing_url(1, " ab ", &[]).is_ok());
    }

    #[test]
    fn reader_urls_encode_the_page_path() {
        assert_eq!(
            reader_url(
                "chapters",
                "/manhua/overgeared-org/?tab=chapters&chapter_page=1"
            ),
            "https://manhuatop.org/api/reader?resource=chapters&path=%2Fmanhua%2Fovergeared-org%2F%3Ftab%3Dchapters%26chapter_page%3D1"
        );
        assert_eq!(
            reader_url("content", "/manhua/overgeared-org/chapter-351/"),
            "https://manhuatop.org/api/reader?resource=content&path=%2Fmanhua%2Fovergeared-org%2Fchapter-351%2F"
        );
    }

    #[test]
    fn chapter_urls_use_the_memo_path() {
        let mut memo = Map::new();
        memo.insert(
            MANGA_PATH.to_owned(),
            Value::from("/manhua/overgeared-org/"),
        );
        let chapter = SChapter {
            url: "chapter-351".to_owned(),
            name: "Chapter 351".to_owned(),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: 0,
            memo,
            ..Default::default()
        };
        assert_eq!(
            ManhuaTop::chapter_url(&chapter).unwrap(),
            "https://manhuatop.org/manhua/overgeared-org/chapter-351/"
        );
    }
}
