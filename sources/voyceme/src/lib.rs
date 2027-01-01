#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.voyce.me";
const GRAPHQL_URL: &str = "https://hasura.voyce.me/v1/graphql";
const STATIC_URL: &str = "https://dlkfxmdtxtzpb.cloudfront.net/";
const SOURCE_ID: i64 = 4_815_322_300_278_778_429;
const PER_PAGE: i32 = 10;
const HOST_OFFSET_SECS: i32 = 7 * 3600;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_UNKNOWN: i32 = 0;

const POPULAR_QUERY: &str = r"query($limit: Int, $offset: Int) {
    voyce_series(
        where: {
            publish: { _eq: 1 },
            type: { id: { _in: [2, 4] } }
        },
        order_by: [{ views_counts: { count: desc_nulls_last } }],
        limit: $limit,
        offset: $offset
    ) {
        id
        slug
        thumbnail
        title
    }
}";

const LATEST_QUERY: &str = r"query($limit: Int, $offset: Int) {
    voyce_series(
        where: {
            publish: { _eq: 1 },
            type: { id: { _in: [2, 4] } }
        },
        order_by: [{ updated_at: desc }],
        limit: $limit,
        offset: $offset
    ) {
        id
        slug
        thumbnail
        title
    }
}";

const SEARCH_QUERY: &str = r"query($searchTerm: String!, $limit: Int, $offset: Int) {
    voyce_series(
        where: {
            publish: { _eq: 1 },
            type: { id: { _in: [2, 4] } },
            title: { _ilike: $searchTerm }
        },
        order_by: [{ views_counts: { count: desc_nulls_last } }],
        limit: $limit,
        offset: $offset
    ) {
        id
        slug
        thumbnail
        title
    }
}";

const UPDATES_QUERY: &str = r"query($slug: String!) {
    voyce_series(
        where: {
            publish: { _eq: 1 },
            type: { id: { _in: [2, 4] } },
            slug: { _eq: $slug }
        },
        limit: 1,
    ) {
        id
        slug
        thumbnail
        title
        description
        status
        author { username }
        genres(order_by: [{ genre: { title: asc } }]) {
            genre { title }
        }

        chapters(order_by: [{ created_at: desc }]) {
            id
            title
            created_at
        }
    }
}";

const PAGES_QUERY: &str = r"query($chapterId: Int!) {
    voyce_chapter_images(
        where: { chapter_id: { _eq: $chapterId } },
        order_by: { sort_order: asc }
    ) {
        image
    }
}";

const BLOCK_ELEMENTS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "br",
    "dd",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
];

const NAMED_ENTITIES: &[(&str, &str)] = &[
    ("amp", "&"),
    ("apos", "'"),
    ("bull", "•"),
    ("copy", "©"),
    ("deg", "°"),
    ("divide", "÷"),
    ("hellip", "…"),
    ("laquo", "«"),
    ("ldquo", "“"),
    ("lsquo", "‘"),
    ("lt", "<"),
    ("gt", ">"),
    ("mdash", "—"),
    ("middot", "·"),
    ("nbsp", " "),
    ("ndash", "–"),
    ("quot", "\""),
    ("raquo", "»"),
    ("rdquo", "”"),
    ("reg", "®"),
    ("rsquo", "’"),
    ("times", "×"),
    ("trade", "™"),
];

#[derive(Serialize)]
struct GraphQlRequest<'a, V> {
    query: &'a str,
    variables: V,
}

#[derive(Serialize)]
struct PageVariables {
    offset: i32,
    limit: i32,
}

#[derive(Serialize)]
struct SearchVariables {
    offset: i32,
    limit: i32,
    #[serde(rename = "searchTerm")]
    search_term: String,
}

#[derive(Serialize)]
struct DetailsVariables<'a> {
    slug: &'a str,
}

#[derive(Serialize)]
struct PagesVariables {
    #[serde(rename = "chapterId")]
    chapter_id: i32,
}

#[derive(Deserialize)]
struct Envelope<T> {
    data: Option<T>,
    errors: Option<Vec<GraphQlError>>,
}

#[derive(Deserialize)]
struct GraphQlError {
    message: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Comic {
    author: Option<Author>,
    chapters: Vec<ComicChapter>,
    description: Option<String>,
    genres: Vec<GenreAggregation>,
    id: i32,
    slug: String,
    status: Option<String>,
    thumbnail: String,
    title: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Author {
    username: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct GenreAggregation {
    genre: Option<Genre>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Genre {
    title: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ComicChapter {
    #[serde(rename = "created_at")]
    created_at: String,
    id: i32,
    title: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SeriesCollection {
    #[serde(rename = "voyce_series")]
    series: Vec<Comic>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ChapterImagesCollection {
    #[serde(rename = "voyce_chapter_images")]
    images: Vec<ComicPage>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ComicPage {
    image: String,
}

pub struct VoyceMe {
    info: SourceInfo,
    net: Net,
}

impl VoyceMe {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "VoyceMe".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("VoyceMe ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn post<V: Serialize, T: DeserializeOwned>(
        &self,
        query: &str,
        variables: V,
        referer: Option<String>,
    ) -> Result<T, SourceError> {
        let body = serde_json::to_vec(&GraphQlRequest { query, variables })
            .map_err(|error| SourceError::Other(format!("serialize graphql request: {error}")))?;
        let mut request = Request::post(GRAPHQL_URL, body)
            .header("Content-Type", "application/json; charset=utf-8");
        if let Some(referer) = referer {
            request = request.header("Referer", referer);
        }
        let response = self.net.send(request).await?.success()?;
        parse_graphql(&response.text())
    }

    async fn series_page<V: Serialize>(
        &self,
        query: &str,
        variables: V,
    ) -> Result<MangasPage, SourceError> {
        let collection: SeriesCollection = self.post(query, variables, None).await?;
        Ok(manga_list(collection))
    }

    async fn fetch_to_file(
        &self,
        url: &str,
        referer: Option<String>,
    ) -> Result<Fetched, SourceError> {
        let mut request = Request::get(url);
        if let Some(referer) = referer {
            request = request.header("Referer", referer);
        }
        Ok(self.net.send(request).await?.success()?.into_fetched())
    }
}

fn parse_graphql<T: DeserializeOwned>(body: &str) -> Result<T, SourceError> {
    let envelope: Envelope<T> = serde_json::from_str(body)
        .map_err(|error| SourceError::Other(format!("parse graphql response: {error}")))?;
    if let Some(errors) = envelope.errors
        && !errors.is_empty()
    {
        let message = errors
            .into_iter()
            .map(|error| error.message)
            .collect::<Vec<_>>()
            .join("\n");
        return Err(SourceError::Other(message));
    }
    envelope.data.ok_or_else(|| {
        SourceError::Other("GraphQL response is missing the 'data' field".to_owned())
    })
}

fn manga_list(collection: SeriesCollection) -> MangasPage {
    let mangas: Vec<SManga> = collection.series.into_iter().map(comic_to_manga).collect();
    MangasPage {
        has_next_page: mangas.len() == usize::try_from(PER_PAGE).unwrap_or(usize::MAX),
        mangas,
    }
}

fn comic_to_manga(comic: Comic) -> SManga {
    let author = comic.author.and_then(|author| author.username);
    let description = fragment_text(&unescape_entities(
        comic.description.as_deref().unwrap_or_default(),
    ));
    let genres = comic
        .genres
        .into_iter()
        .filter_map(|aggregation| aggregation.genre.and_then(|genre| genre.title))
        .collect::<Vec<_>>()
        .join(", ");
    SManga {
        url: format!("/series/{}", comic.slug),
        title: Some(comic.title),
        thumbnail_url: Some(format!("{STATIC_URL}{}", comic.thumbnail)),
        author: Some(author.unwrap_or_default()),
        description: Some(description),
        genre: Some(genres),
        status: match comic.status.as_deref().unwrap_or_default() {
            "completed" => STATUS_COMPLETED,
            "ongoing" => STATUS_ONGOING,
            _ => STATUS_UNKNOWN,
        },
        ..SManga::default()
    }
}

fn chapter_to_schapter(chapter: ComicChapter, slug: &str) -> SChapter {
    SChapter {
        url: format!("/series/{slug}/{}#comic", chapter.id),
        name: chapter.title,
        date_upload: parse_date(&chapter.created_at),
        ..SChapter::default()
    }
}

fn parse_date(raw: &str) -> i64 {
    let Some(head) = raw.get(..10) else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(head, "%Y-%m-%d") else {
        return 0;
    };
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    let Some(zone) = FixedOffset::east_opt(HOST_OFFSET_SECS) else {
        return 0;
    };
    zone.from_local_datetime(&naive)
        .single()
        .map_or(0, |instant| instant.timestamp_millis())
}

fn unescape_entities(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        if let Some((decoded, length)) = entity_at(tail) {
            out.push_str(&decoded);
            rest = &tail[length..];
        } else {
            out.push('&');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

fn entity_at(tail: &str) -> Option<(String, usize)> {
    let end = tail.find(';')?;
    let body = tail.get(1..end)?;
    let decoded = if let Some(hex) = body.strip_prefix("#x").or_else(|| body.strip_prefix("#X")) {
        char::from_u32(u32::from_str_radix(hex, 16).ok()?)?.to_string()
    } else if let Some(decimal) = body.strip_prefix('#') {
        char::from_u32(decimal.parse::<u32>().ok()?)?.to_string()
    } else {
        NAMED_ENTITIES
            .iter()
            .find(|(name, _)| *name == body)
            .map(|(_, value)| (*value).to_owned())?
    };
    Some((decoded, end + 1))
}

fn fragment_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let bytes = html.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes.get(index) == Some(&b'<') {
            let (tag, next) = tag_at(html, index);
            if tag.as_deref().is_some_and(is_block_tag) {
                out.push(' ');
            }
            index = next;
            continue;
        }
        let character = html[index..].chars().next().unwrap_or_default();
        out.push(character);
        index += character.len_utf8();
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn tag_at(html: &str, start: usize) -> (Option<String>, usize) {
    let tail = &html[start..];
    if tail.starts_with("<!--") {
        let next = tail.find("-->").map_or(html.len(), |end| start + end + 3);
        return (None, next);
    }
    let Some(end) = tail.find('>') else {
        return (None, html.len());
    };
    let inner = tail.get(1..end).unwrap_or_default();
    let name: String = inner
        .trim_start_matches('/')
        .chars()
        .take_while(char::is_ascii_alphanumeric)
        .collect();
    (Some(name.to_ascii_lowercase()), start + end + 1)
}

fn is_block_tag(tag: &str) -> bool {
    BLOCK_ELEMENTS.contains(&tag)
}

#[async_trait]
impl Source for VoyceMe {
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
        let variables = PageVariables {
            offset: (page - 1) * PER_PAGE,
            limit: PER_PAGE,
        };
        self.series_page(POPULAR_QUERY, variables).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let variables = PageVariables {
            offset: (page - 1) * PER_PAGE,
            limit: PER_PAGE,
        };
        self.series_page(LATEST_QUERY, variables).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let variables = SearchVariables {
            offset: (page - 1) * PER_PAGE,
            limit: PER_PAGE,
            search_term: format!("%{query}%"),
        };
        self.series_page(SEARCH_QUERY, variables).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga
            .url
            .split_once("/series/")
            .map_or(manga.url.as_str(), |(_, rest)| rest)
            .split('/')
            .next()
            .unwrap_or_default()
            .to_owned();
        let referer = Some(format!("{BASE_URL}{}", manga.url));
        let collection: SeriesCollection = self
            .post(UPDATES_QUERY, DetailsVariables { slug: &slug }, referer)
            .await?;
        let comic = collection
            .series
            .into_iter()
            .next()
            .ok_or_else(|| SourceError::Other("List is empty.".to_owned()))?;
        let mut seen: Vec<String> = Vec::new();
        let mut comic = comic;
        let slug = comic.slug.clone();
        let chapters = std::mem::take(&mut comic.chapters)
            .into_iter()
            .filter(|chapter| {
                if seen.contains(&chapter.title) {
                    false
                } else {
                    seen.push(chapter.title.clone());
                    true
                }
            })
            .map(|chapter| chapter_to_schapter(chapter, &slug))
            .collect();
        let mut details = comic_to_manga(comic);
        details.initialized = true;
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
        let raw = chapter.url.rsplit('/').next().unwrap_or_default();
        let raw = raw.split('#').next().unwrap_or_default();
        let chapter_id: i32 = raw
            .parse()
            .map_err(|_error| SourceError::Other(format!("invalid chapter id: {raw}")))?;
        let collection: ChapterImagesCollection = self
            .post(PAGES_QUERY, PagesVariables { chapter_id }, None)
            .await?;
        Ok(collection
            .images
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: BASE_URL.to_owned(),
                image_url: Some(format!("{STATIC_URL}{}", image.image)),
                music_key: None,
            })
            .collect())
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
        let fetched = self.fetch_to_file(&url, Some(page.url.clone())).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url, None).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_numeric_and_named_entities() {
        assert_eq!(
            unescape_entities("He doesn&#x27;t &amp; won&#39;t &#8212; ever"),
            "He doesn't & won't — ever"
        );
        assert_eq!(
            unescape_entities("&#x3C;p&#x3E;hi&#x3C;/p&#x3E;"),
            "<p>hi</p>"
        );
        assert_eq!(unescape_entities("no entities"), "no entities");
        assert_eq!(unescape_entities("lone & ampersand"), "lone & ampersand");
    }

    #[test]
    fn fragment_text_joins_block_elements_with_a_space() {
        assert_eq!(fragment_text("<p>first</p><p>second</p>"), "first second");
        assert_eq!(fragment_text("plain   text\n here"), "plain text here");
        assert_eq!(fragment_text("<b>bold</b>after"), "boldafter");
        assert_eq!(fragment_text("<div><p>a</p> <p>b</p></div>"), "a b");
    }

    #[test]
    fn chapter_dates_use_the_recorder_timezone() {
        assert_eq!(parse_date("2025-11-09T12:03:41.131139"), 1_762_621_200_000);
        assert_eq!(parse_date("2025-11-09"), 1_762_621_200_000);
        assert_eq!(parse_date("nope"), 0);
        assert_eq!(parse_date(""), 0);
    }

    #[test]
    fn chapter_urls_carry_the_slug_and_comic_marker() {
        let chapter = ComicChapter {
            id: 32176,
            title: "Extra: Season 4 Art".to_owned(),
            created_at: "2025-11-09T12:03:41.131139".to_owned(),
        };
        let chapter = chapter_to_schapter(chapter, "god-game");
        assert_eq!(chapter.url, "/series/god-game/32176#comic");
        assert_eq!(chapter.date_upload, 1_762_621_200_000);
    }

    #[test]
    fn series_pages_report_more_when_the_page_is_full() {
        let full = SeriesCollection {
            series: (0..PER_PAGE)
                .map(|index| Comic {
                    id: index,
                    slug: format!("series-{index}"),
                    thumbnail: "cover.jpeg".to_owned(),
                    title: format!("Series {index}"),
                    ..Comic::default()
                })
                .collect(),
        };
        let page = manga_list(full);
        assert!(page.has_next_page);
        assert_eq!(page.mangas.first().unwrap().url, "/series/series-0");
        assert_eq!(
            page.mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://dlkfxmdtxtzpb.cloudfront.net/cover.jpeg")
        );
        let short = SeriesCollection::default();
        assert!(!manga_list(short).has_next_page);
    }
}
