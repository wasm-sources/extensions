#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{TimeZone, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangack.com";
const PAGE_SIZE: i32 = 24;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

static IMG_SRC_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"<img[^>]+src=["']([^"']+)["']"#).ok());
static SKIP_ASSET_REGEX: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)/wp-content/(?:themes|plugins)/|/(?:logo|icon|cropped|preroll|placeholder|loading|spinner|chainsaw)[^/]*\.(?:png|jpe?g|webp|gif|svg)",
    )
    .ok()
});
static RELATIVE_NUMBER_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(\d+)").ok());
static ENTITY_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"&(#?[a-zA-Z0-9]+);").ok());

const TYPE_OPTIONS: &[(&str, &str)] = &[
    ("Any", ""),
    ("Manga", "30"),
    ("Manhua", "31"),
    ("Manhwa", "32"),
    ("OEL", "1305"),
];

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Any", ""),
    ("Ongoing", "34"),
    ("Completed", "35"),
    ("Hiatus", "347"),
    ("Updating", "839"),
];

const SORT_OPTIONS: &[&str] = &["Date posted", "Date updated", "Title", "Slug"];

pub struct Mangack {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl Mangack {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 7_208_855_238_528_281_651,
                name: "Mangack".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Mangack ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn fetch(&self, url: &str) -> Result<ext_common::Response, SourceError> {
        self.net.send(Request::get(url)).await?.success()
    }

    fn now_ms(&self) -> i64 {
        (self.now)()
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.fetch(url).await?.into_fetched())
    }

    async fn parse_list(&self, url: &str, page: i32) -> Result<MangasPage, SourceError> {
        let response = self.fetch(url).await?;
        let total_pages = response
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("x-wp-totalpages"))
            .and_then(|(_, value)| value.trim().parse::<i32>().ok())
            .unwrap_or(1);
        let items: Vec<MangaDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let mangas = items.into_iter().map(MangaDto::into_manga).collect();
        Ok(MangasPage {
            mangas,
            has_next_page: page < total_pages,
        })
    }
}

#[async_trait]
impl Source for Mangack {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(base_filters())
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
        let mut url = list_url(page)?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("orderby", "date");
            pairs.append_pair("order", "desc");
        }
        self.parse_list(url.as_str(), page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let path = if page <= 1 {
            "/updates/".to_owned()
        } else {
            format!("/updates/page/{page}/")
        };
        let response = self.fetch(&format!("{BASE_URL}{path}")).await?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let card_sel = parse_selector(".latestmanga .Latest_chapter_update")?;
        let link_sel = parse_selector(r#"a[href*="/manga/"]"#)?;
        let img_sel = parse_selector("img")?;
        let mut mangas = Vec::new();
        for card in doc.select(&card_sel) {
            let Some(link) = card.select(&link_sel).next() else {
                continue;
            };
            let url = abs_url(&base, link, "href");
            if url.is_empty() {
                continue;
            }
            let title = link
                .attr("title")
                .filter(|title| !title.trim().is_empty())
                .map_or_else(|| text(link), str::to_owned);
            let thumbnail_url = card.select(&img_sel).next().map(|img| img_attr(&base, img));
            mangas.push(make_manga(title, strip_domain(&url), thumbnail_url));
        }
        let next_sel = parse_selector(".pagination a.next, a.next.page-numbers")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_sel).next().is_some(),
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut state = SearchState::default();
        for change in filters {
            state.apply(change);
        }
        let mut url = list_url(page)?;
        {
            let mut pairs = url.query_pairs_mut();
            let query = query.trim();
            if !query.is_empty() {
                pairs.append_pair("search", query);
            }
            if let Some((_, value)) = TYPE_OPTIONS.get(state.type_index)
                && !value.is_empty()
            {
                pairs.append_pair("comic-type", value);
            }
            if let Some((_, value)) = STATUS_OPTIONS.get(state.status_index)
                && !value.is_empty()
            {
                pairs.append_pair("manga-status", value);
            }
            let order_by = match state.sort.index {
                1 => "modified",
                2 => "title",
                3 => "slug",
                _ => "date",
            };
            let order = if state.sort.ascending { "asc" } else { "desc" };
            pairs.append_pair("orderby", order_by);
            pairs.append_pair("order", order);
        }
        self.parse_list(url.as_str(), page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self.fetch(&format!("{BASE_URL}{}", manga.url)).await?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let mut details = parse_manga_details(&doc, &base)?;
        details.url.clone_from(&manga.url);
        details.memo = manga.memo;
        let chapters = parse_chapters(&doc, &base, self.now_ms());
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
        let trimmed = chapter.url.trim_matches('/');
        let slug = trimmed.rsplit('/').next().unwrap_or("");
        let mut url = Url::parse(&format!("{BASE_URL}/wp-json/wp/v2/chapter"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("slug", slug);
            pairs.append_pair("_fields", "id,content");
        }
        let response = self.fetch(url.as_str()).await?;
        let items: Vec<ChapterContentDto> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let Some(item) = items.into_iter().next() else {
            return Ok(Vec::new());
        };
        let html = item
            .content
            .map_or_else(String::new, |content| content.rendered);
        let Some(regex) = IMG_SRC_REGEX.as_ref() else {
            return Ok(Vec::new());
        };
        let skip = SKIP_ASSET_REGEX.as_ref();
        Ok(regex
            .captures_iter(&html)
            .filter_map(|capture| capture.get(1))
            .map(|src| src.as_str())
            .filter(|src| skip.is_none_or(|skip| !skip.is_match(src)))
            .enumerate()
            .map(|(index, src)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(src.to_owned()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Err(SourceError::Other("missing image url".to_owned())),
        }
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

#[derive(Deserialize)]
struct MangaDto {
    link: String,
    title: RenderedDto,
    #[serde(rename = "_embedded")]
    embedded: Option<EmbeddedDto>,
}

impl MangaDto {
    fn into_manga(self) -> SManga {
        let cover = self
            .embedded
            .and_then(|embedded| embedded.featured_media)
            .and_then(|media| media.into_iter().next())
            .and_then(|media| media.source_url);
        make_manga(
            decode_entities(&self.title.rendered),
            strip_domain(&self.link),
            cover,
        )
    }
}

#[derive(Deserialize)]
struct RenderedDto {
    #[serde(default)]
    rendered: String,
}

#[derive(Deserialize)]
struct EmbeddedDto {
    #[serde(rename = "wp:featuredmedia")]
    featured_media: Option<Vec<FeaturedMediaDto>>,
}

#[derive(Deserialize)]
struct FeaturedMediaDto {
    source_url: Option<String>,
}

#[derive(Deserialize)]
struct ChapterContentDto {
    content: Option<RenderedDto>,
}

fn list_url(page: i32) -> Result<Url, SourceError> {
    let mut url = Url::parse(&format!("{BASE_URL}/wp-json/wp/v2/manga"))
        .map_err(|error| SourceError::Other(error.to_string()))?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("page", &page.to_string());
        pairs.append_pair("per_page", &PAGE_SIZE.to_string());
        pairs.append_pair("_embed", "wp:featuredmedia");
    }
    Ok(url)
}

fn make_manga(title: String, url: String, thumbnail_url: Option<String>) -> SManga {
    SManga {
        url,
        title: Some(title),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn parse_manga_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let article = select_first(doc, "article");
    let classes: Vec<&str> = article
        .and_then(|article| article.attr("class"))
        .map_or_else(Vec::new, |class| class.split_whitespace().collect());
    let title = select_first(doc, "h1.entry-title")
        .map(text)
        .or_else(|| {
            select_first(doc, r#"meta[property="og:title"]"#)
                .and_then(|meta| meta.attr("content").map(str::to_owned))
                .map(|title| title.strip_suffix(" mangack").unwrap_or(&title).to_owned())
        })
        .ok_or_else(|| SourceError::Other("Title not found".to_owned()))?;
    let thumbnail_url = select_first(doc, r#"meta[property="og:image"]"#)
        .and_then(|meta| meta.attr("content").map(str::to_owned))
        .or_else(|| {
            article
                .and_then(|article| select_first_in(article, "figure img, .mediumthumbnail1 img"))
                .map(|img| img_attr(base, img))
        });
    let type_name = classes
        .iter()
        .find_map(|class| class.strip_prefix("comic-type-"))
        .map(humanize_slug);
    let mut genre_names: Vec<String> = classes
        .iter()
        .filter_map(|class| class.strip_prefix("Genres-"))
        .map(humanize_slug)
        .collect();
    if let Some(type_name) = type_name {
        genre_names.push(type_name);
    }
    let genre = genre_names
        .into_iter()
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    let status_slug = classes
        .iter()
        .find_map(|class| class.strip_prefix("manga-status-"));
    let metadata = build_description(doc, article);
    Ok(SManga {
        url: String::new(),
        title: Some(title),
        artist: None,
        author: None,
        description: metadata.description,
        stats: metadata.stats,
        alt_titles: metadata.alt_titles,
        extra_info: metadata.extra_info,
        genre: (!genre.is_empty()).then_some(genre),
        status: parse_status(status_slug),
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn build_description(doc: &Html, article: Option<ElementRef<'_>>) -> SManga {
    let synopsis = select_first(doc, r#"meta[property="og:description"]"#)
        .and_then(|meta| meta.attr("content").map(str::trim).map(str::to_owned))
        .filter(|synopsis| !synopsis.is_empty());
    let scope = article.unwrap_or_else(|| doc.root_element());
    let mut infobox: Vec<(String, String)> = Vec::new();
    if let Ok(sel) = parse_selector("table.infobox tr") {
        for row in scope.select(&sel) {
            let label = select_first_in(row, "td:first-child, th:first-child")
                .map_or_else(String::new, text);
            let raw_value = select_first_in(row, "td:nth-child(2), th:nth-child(2)")
                .map_or_else(String::new, text);
            let value = if raw_value.contains("Warning") {
                String::new()
            } else {
                raw_value
            };
            if let Some(slot) = infobox.iter_mut().find(|(key, _)| *key == label) {
                slot.1 = value;
            } else {
                infobox.push((label, value));
            }
        }
    }
    let lookup = |label: &str| {
        infobox
            .iter()
            .find(|(key, _)| key == label)
            .map(|(_, value)| value.clone())
            .filter(|value| !value.is_empty())
    };
    let follow = |prefix: &str| {
        select_first_where(doc, ".follow-text", |el| {
            text(el).to_lowercase().starts_with(prefix)
        })
        .map(text)
        .filter(|value| !value.is_empty())
    };
    let followers = follow("followers");
    let views = follow("views");
    let stats = ext_common::api::MangaStats {
        views: views.as_deref().and_then(parse_count),
        followers: followers.as_deref().and_then(parse_count),
        likes: None,
    };
    let mut parts = Vec::new();
    if let Some(synopsis) = synopsis {
        parts.push(synopsis);
    }
    if let Some(value) = lookup("Alternative") {
        parts.push(format!("Alternative: {value}"));
    }
    if let Some(value) = lookup("Realized in") {
        parts.push(format!("Year: {value}"));
    }
    if let Some(value) = followers {
        parts.push(value);
    }
    if let Some(value) = views {
        parts.push(value);
    }
    let joined = parts.join("\n\n");
    SManga {
        description: (!joined.is_empty()).then_some(joined),
        stats,
        alt_titles: lookup("Alternative").into_iter().collect(),
        extra_info: [("Year", lookup("Realized in"))]
            .into_iter()
            .filter_map(|(label, value)| {
                Some(ext_common::api::ExtraInfo {
                    label: label.into(),
                    value: value.filter(|v| !v.trim().is_empty())?,
                })
            })
            .collect(),
        ..SManga::default()
    }
}

fn parse_chapters(doc: &Html, base: &Url, now_ms: i64) -> Vec<SChapter> {
    let Ok(sel) = parse_selector("ul.chapterslist li") else {
        return Vec::new();
    };
    let Ok(link_sel) = parse_selector(r#"a.title, a[href*="/chapter/"]"#) else {
        return Vec::new();
    };
    let date_sel = parse_selector(".entry-date").ok();
    doc.select(&sel)
        .filter_map(|li| {
            let link = li.select(&link_sel).next()?;
            let url = abs_url(base, link, "href");
            if url.is_empty() {
                return None;
            }
            let name = own_text(link);
            let name = if name.is_empty() { text(link) } else { name };
            let date = date_sel
                .as_ref()
                .and_then(|sel| li.select(sel).next())
                .map(text);
            Some(SChapter {
                url: strip_domain(&url),
                name,
                chapter_number: -1.0,
                scanlator: None,
                date_upload: parse_chapter_date(date.as_deref(), now_ms),
                memo: Map::new(),
                ..Default::default()
            })
        })
        .collect()
}

fn parse_status(slug: Option<&str>) -> i32 {
    match slug.map(str::to_lowercase).as_deref() {
        Some("ongoing" | "publishing" | "updating") => 1,
        Some("completed" | "complete" | "finished") => 2,
        Some("hiatus" | "on-hiatus" | "on-hold") => 6,
        Some("cancelled" | "canceled") => 5,
        Some("dropped") => 7,
        _ => 0,
    }
}

fn humanize_slug(slug: &str) -> String {
    slug.split('-')
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_chapter_date(raw: Option<&str>, now_ms: i64) -> i64 {
    let Some(raw) = raw.filter(|raw| !raw.is_empty()) else {
        return 0;
    };
    let lowered = raw.to_lowercase();
    let number = RELATIVE_NUMBER_REGEX
        .as_ref()
        .and_then(|regex| regex.captures(&lowered))
        .and_then(|captures| captures.get(1))
        .and_then(|value| value.as_str().parse::<i64>().ok());
    if let Some(number) = number {
        let unit = if lowered.contains("second") {
            Some(1_000)
        } else if lowered.contains("minute") {
            Some(60_000)
        } else if lowered.contains("hour") {
            Some(3_600_000)
        } else if lowered.contains("day") {
            Some(86_400_000)
        } else if lowered.contains("week") {
            Some(604_800_000)
        } else if lowered.contains("month") {
            Some(2_592_000_000)
        } else if lowered.contains("year") {
            Some(31_536_000_000)
        } else {
            None
        };
        return unit.map_or(0, |unit| now_ms - number.saturating_mul(unit));
    }
    parse_absolute_date(raw)
}

fn parse_absolute_date(raw: &str) -> i64 {
    let parts: Vec<&str> = raw.split_whitespace().collect();
    let [first, second, third] = parts.as_slice() else {
        return 0;
    };
    let month = match first.to_lowercase().as_str() {
        "january" => 1,
        "february" => 2,
        "march" => 3,
        "april" => 4,
        "may" => 5,
        "june" => 6,
        "july" => 7,
        "august" => 8,
        "september" => 9,
        "october" => 10,
        "november" => 11,
        "december" => 12,
        _ => return 0,
    };
    let day = second.trim_end_matches(',').parse::<u32>().unwrap_or(0);
    let year = third.parse::<i32>().unwrap_or(0);
    Utc.with_ymd_and_hms(year, month, day, 0, 0, 0)
        .single()
        .map_or(0, |date| date.timestamp_millis())
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn select_first<'a>(doc: &'a Html, css: &str) -> Option<ElementRef<'a>> {
    let sel = Selector::parse(css).ok()?;
    doc.select(&sel).next()
}

fn select_first_in<'a>(scope: ElementRef<'a>, css: &str) -> Option<ElementRef<'a>> {
    let sel = Selector::parse(css).ok()?;
    scope.select(&sel).next()
}

fn select_first_where<'a>(
    doc: &'a Html,
    css: &str,
    predicate: impl Fn(ElementRef<'a>) -> bool,
) -> Option<ElementRef<'a>> {
    let sel = Selector::parse(css).ok()?;
    doc.select(&sel).find(|element| predicate(*element))
}

fn text(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn own_text(el: ElementRef<'_>) -> String {
    let raw: String = el
        .children()
        .filter_map(|child| match child.value() {
            scraper::Node::Text(node) => Some(node.text.as_ref()),
            scraper::Node::Element(element) if element.name() == "br" => Some(" "),
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Element(_)
            | scraper::Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn img_attr(base: &Url, el: ElementRef<'_>) -> String {
    if el.attr("data-src").is_some() {
        abs_url(base, el, "data-src")
    } else if el.attr("data-lazy-src").is_some() {
        abs_url(base, el, "data-lazy-src")
    } else if let Some(srcset) = el.attr("srcset") {
        let first = srcset.trim().split(' ').next().unwrap_or("");
        if first.is_empty() {
            String::new()
        } else {
            base.join(first)
                .map_or_else(|_| String::new(), |url| url.to_string())
        }
    } else {
        abs_url(base, el, "src")
    }
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base
            .join(value)
            .map_or_else(|_| String::new(), |url| url.to_string()),
        _ => String::new(),
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(|_| raw_url.to_owned(), |parsed| parsed.path().to_owned())
}

struct SearchState {
    type_index: usize,
    status_index: usize,
    sort: SortSelection,
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            type_index: 0,
            status_index: 0,
            sort: SortSelection {
                index: 0,
                ascending: false,
            },
        }
    }
}

impl SearchState {
    fn apply(&mut self, change: &FilterChange) {
        match change.position {
            0 => {
                if let Some(index) = change
                    .select_state
                    .and_then(|state| usize::try_from(state).ok())
                {
                    self.type_index = index;
                }
            }
            1 => {
                if let Some(index) = change
                    .select_state
                    .and_then(|state| usize::try_from(state).ok())
                {
                    self.status_index = index;
                }
            }
            2 => {
                if let Some(sort) = change.sort_state {
                    self.sort = sort;
                }
            }
            _ => {}
        }
    }
}

fn base_filters() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Type".to_owned(),
            values: TYPE_OPTIONS
                .iter()
                .map(|(name, _)| (*name).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "Status".to_owned(),
            values: STATUS_OPTIONS
                .iter()
                .map(|(name, _)| (*name).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Sort {
            name: "Sort by".to_owned(),
            values: SORT_OPTIONS.iter().map(|name| (*name).to_owned()).collect(),
            default: Some(SortSelection {
                index: 0,
                ascending: false,
            }),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: FILTER_HINT.to_owned(),
        },
    ]
}

fn decode_entities(input: &str) -> String {
    let Some(regex) = ENTITY_REGEX.as_ref() else {
        return input.to_owned();
    };
    regex
        .replace_all(input, |captures: &regex::Captures<'_>| {
            let entity = &captures[1];
            match entity {
                "amp" => "&".to_owned(),
                "lt" => "<".to_owned(),
                "gt" => ">".to_owned(),
                "quot" | "rdquo" | "#8221" | "ldquo" | "#8220" => "\"".to_owned(),
                "apos" | "#39" | "rsquo" | "#8217" | "lsquo" | "#8216" => "'".to_owned(),
                "nbsp" => " ".to_owned(),
                "hellip" => "…".to_owned(),
                "mdash" => "—".to_owned(),
                "ndash" => "–".to_owned(),
                _ => entity
                    .strip_prefix('#')
                    .and_then(|code| code.parse::<u32>().ok())
                    .and_then(char::from_u32)
                    .map_or_else(|| captures[0].to_owned(), |ch| ch.to_string()),
            }
        })
        .into_owned()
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
    fn relative_dates_use_the_requested_unit() {
        let now = 1_700_000_000_000;
        assert_eq!(
            parse_chapter_date(Some("17 hours ago"), now),
            now - 61_200_000
        );
        assert_eq!(
            parse_chapter_date(Some("2 days ago"), now),
            now - 172_800_000
        );
        assert_eq!(
            parse_chapter_date(Some("5 minutes ago"), now),
            now - 300_000
        );
        assert_eq!(parse_chapter_date(Some("17 fortnights ago"), now), 0);
        assert_eq!(parse_chapter_date(None, now), 0);
    }

    #[test]
    fn absolute_dates_are_utc_midnight() {
        assert_eq!(parse_absolute_date("January 2, 2020"), 1_577_923_200_000);
        assert_eq!(parse_absolute_date("not a date"), 0);
    }

    #[test]
    fn entity_decoding_covers_named_and_numeric_forms() {
        assert_eq!(decode_entities("a &amp; b &#8217;c&#8217;"), "a & b 'c'");
        assert_eq!(decode_entities("&unknown;"), "&unknown;");
        assert_eq!(decode_entities("&#65;"), "A");
    }

    #[test]
    fn slug_humanizing_titlecases_each_word() {
        assert_eq!(humanize_slug("on-hold"), "On Hold");
        assert_eq!(humanize_slug("shounen"), "Shounen");
    }
}
