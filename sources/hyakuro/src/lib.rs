#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::form_urlencoded::Serializer;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hyakuro.net";
const SOURCE_ID: i64 = 4_981_643_024_311_726_529;
const STATUS_POSITION: i32 = 1;
const CATEGORY_POSITION: i32 = 2;

const STATUSES: &[&str] = &["All", "Ongoing", "Completed", "Dropped", "Oneshot"];

const CATEGORIES: &[&str] = &[
    "Action",
    "Adult",
    "Adventure",
    "Comedy",
    "Doujinshi",
    "Drama",
    "Ecchi",
    "Fantasy",
    "Gender Bender",
    "Harem",
    "Hentai",
    "Historical",
    "Horror",
    "Josei",
    "Lolicon",
    "Martial Arts",
    "Mature",
    "Mecha",
    "Mystery",
    "Psychological",
    "Romance",
    "School Life",
    "Sci-fi",
    "Seinen",
    "Shotacon",
    "Shoujo",
    "Shoujo Ai",
    "Shounen",
    "Shounen Ai",
    "Slice of Life",
    "Smut",
    "Sports",
    "Supernatural",
    "Tragedy",
    "Webtoon",
    "Yaoi",
    "Yuri",
];

#[derive(Deserialize)]
struct PaginatedResponse {
    data: Vec<MangaResponse>,
    meta: Meta,
}

#[derive(Deserialize)]
struct MangaResponse {
    attributes: MangaAttributes,
}

#[derive(Deserialize)]
struct MangaAttributes {
    #[serde(rename = "Title")]
    title: String,
    slug: String,
    #[serde(rename = "Synopsis")]
    synopsis: Option<String>,
    #[serde(rename = "Artist")]
    artist: Option<String>,
    #[serde(rename = "Author")]
    author: Option<String>,
    #[serde(rename = "Status")]
    status: Option<String>,
    #[serde(rename = "Cover")]
    cover: Option<CoverObject>,
    #[serde(rename = "Chapters")]
    chapters: Option<Vec<ChapterInListDto>>,
    #[serde(rename = "Categories")]
    categories: Option<Vec<String>>,
    #[serde(rename = "Longstrip")]
    longstrip: Option<bool>,
    #[serde(rename = "Oneshot")]
    oneshot: Option<bool>,
    #[serde(rename = "publishedAt")]
    published_at: Option<String>,
}

#[derive(Deserialize)]
struct CoverObject {
    data: CoverData,
}

#[derive(Deserialize)]
struct CoverData {
    attributes: CoverAttributes,
}

#[derive(Deserialize)]
struct CoverAttributes {
    url: String,
}

#[derive(Deserialize)]
struct ChapterInListDto {
    id: i64,
    #[serde(rename = "Chapter")]
    chapter: f32,
    #[serde(rename = "Title")]
    title: Option<String>,
    #[serde(rename = "TranslatedOn")]
    translated_on: Option<String>,
    #[serde(rename = "Pages")]
    pages: Option<PageListDto>,
}

#[derive(Deserialize)]
struct PageListDto {
    data: Vec<PageData>,
}

#[derive(Deserialize)]
struct PageData {
    attributes: PageAttributes,
}

#[derive(Deserialize)]
struct PageAttributes {
    url: String,
}

#[derive(Deserialize)]
struct Meta {
    pagination: Pagination,
}

#[derive(Deserialize)]
struct Pagination {
    page: i64,
    #[serde(rename = "pageCount")]
    page_count: i64,
}

fn manga_status(status: Option<&str>) -> i32 {
    match status {
        Some("Ongoing") => 1,
        Some("Completed") => 2,
        Some("Dropped") => 7,
        _ => 0,
    }
}

fn chapter_name(chapter: &ChapterInListDto, oneshot: Option<bool>, number: &str) -> String {
    match (&chapter.title, oneshot) {
        (None, Some(true)) => "Oneshot".to_owned(),
        (Some(title), Some(true)) => format!("Oneshot - {title}"),
        (Some(title), Some(false)) => format!("Chapter {number} - {title}"),
        _ => format!("Chapter {number}"),
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "chapter numbers are small whole numbers here"
)]
fn float_text(chapter: f32) -> String {
    if chapter.fract() == 0.0 {
        format!("{}.0", chapter as i64)
    } else {
        format!("{chapter}")
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "chapter numbers are small whole numbers here"
)]
fn chapter_number_text(chapter: f32) -> String {
    if chapter.fract() == 0.0 {
        format!("{}", chapter as i64)
    } else {
        format!("{chapter}")
    }
}

fn to_manga(attributes: &MangaAttributes) -> SManga {
    let genres = attributes
        .categories
        .as_ref()
        .map_or_else(Vec::new, |categories| {
            let mut values = categories.clone();
            if attributes.longstrip == Some(true) {
                values.push("Longstrip".to_owned());
            }
            if attributes.oneshot == Some(true) {
                values.push("Oneshot".to_owned());
            }
            values
        });
    SManga {
        url: format!("/manga/{}", attributes.slug),
        title: Some(attributes.title.clone()),
        thumbnail_url: attributes
            .cover
            .as_ref()
            .map(|cover| format!("{BASE_URL}/backend{}", cover.data.attributes.url)),
        artist: attributes.artist.clone(),
        author: attributes.author.clone(),
        status: manga_status(attributes.status.as_deref()),
        description: attributes.synopsis.clone(),
        genre: None,
        genres,
        ..SManga::default()
    }
}

fn to_schapter(chapter: &ChapterInListDto, slug: &str, attributes: &MangaAttributes) -> SChapter {
    let number = chapter_number_text(chapter.chapter);
    let date = chapter
        .translated_on
        .clone()
        .or_else(|| attributes.published_at.clone());
    SChapter {
        url: format!("{slug}#{}#{}", float_text(chapter.chapter), chapter.id),
        name: chapter_name(chapter, attributes.oneshot, &number),
        number: Some(chapter.chapter.to_string()),
        chapter_number: chapter.chapter,
        date_upload: parse_date(date.as_deref()),
        ..SChapter::default()
    }
}

fn parse_date(text: Option<&str>) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    if text.contains('T') {
        return DateTime::parse_from_rfc3339(text).map_or(0, |date| date.timestamp_millis());
    }
    let Some(offset) = FixedOffset::east_opt(7 * 3_600) else {
        return 0;
    };
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|midnight| offset.from_local_datetime(&midnight).single())
        .map_or(0, |instant| instant.timestamp_millis())
}

fn chapter_web_url(chapter_url: &str) -> String {
    let parts: Vec<&str> = chapter_url.split('#').collect();
    let slug = parts.first().copied().unwrap_or_default();
    let number = parts.get(1).copied().unwrap_or_default();
    format!("{BASE_URL}/manga/{slug}/read/{number}/1")
}

pub struct Hyakuro {
    info: SourceInfo,
    net: Net,
}

impl Hyakuro {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Hyakuro Translations".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Hyakuro Translations ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn mangas_url() -> String {
        format!("{BASE_URL}/backend/api/mangas")
    }

    async fn get_json(&self, url: String) -> Result<PaginatedResponse, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn list(&self, url: String) -> Result<MangasPage, SourceError> {
        let result = self.get_json(url).await?;
        Ok(MangasPage {
            mangas: result
                .data
                .iter()
                .map(|manga| to_manga(&manga.attributes))
                .collect(),
            has_next_page: result.meta.pagination.page < result.meta.pagination.page_count,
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

fn query_url(base: &str, pairs: &[(String, String)]) -> String {
    let mut serializer = Serializer::new(String::new());
    for (key, value) in pairs {
        serializer.append_pair(key, value);
    }
    format!("{base}?{}", serializer.finish())
}

fn pair(key: &str, value: &str) -> (String, String) {
    (key.to_owned(), value.to_owned())
}

#[async_trait]
impl Source for Hyakuro {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "NOTE: Search query will be applied to filters".to_owned(),
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUSES.iter().map(|status| (*status).to_owned()).collect(),
                default: 0,
            },
            Filter::Group {
                name: "Categories".to_owned(),
                filters: CATEGORIES
                    .iter()
                    .map(|category| Filter::CheckBox {
                        name: (*category).to_owned(),
                        default: false,
                    })
                    .collect(),
            },
        ])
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
        let url = query_url(
            &Self::mangas_url(),
            &[
                pair("populate", "Cover,Chapters"),
                pair("sort", "Title:asc"),
                pair("pagination[page]", &page.to_string()),
            ],
        );
        self.list(url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = query_url(
            &Self::mangas_url(),
            &[
                pair("populate", "Cover,Chapters"),
                pair("sort", "updatedAt:desc"),
                pair("pagination[page]", &page.to_string()),
            ],
        );
        self.list(url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut pairs = vec![
            pair("pagination[page]", &page.to_string()),
            pair("populate", "Cover,Chapters"),
            pair("sort", "updatedAt:desc"),
        ];
        if !query.trim().is_empty() {
            pairs.push(pair("filters[Title][$containsi]", query));
        }
        let status = selected_state(filters, STATUS_POSITION).unwrap_or(0);
        if status != 0 {
            match STATUSES.get(status) {
                Some(&"Oneshot") => pairs.push(pair("filters[Oneshot][$eq]", "true")),
                Some(value) => pairs.push(pair("filters[Status][$eq]", value)),
                None => {}
            }
        }
        let mut selected = category_selection(filters);
        selected.sort_unstable();
        for (offset, index) in selected.into_iter().enumerate() {
            if let Some(category) = CATEGORIES.get(index) {
                pairs.push(pair(
                    &format!("filters[$and][{}][Categories][$containsi]", offset + 1),
                    category,
                ));
            }
        }
        self.list(query_url(&Self::mangas_url(), &pairs)).await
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
            .split_once("/manga/")
            .map_or(manga.url.as_str(), |(_, slug)| slug)
            .to_owned();
        let url = query_url(
            &Self::mangas_url(),
            &[
                pair("filters[slug][$eq]", &slug),
                pair("populate", "Cover,Chapters"),
            ],
        );
        let attributes = self
            .get_json(url)
            .await?
            .data
            .into_iter()
            .next()
            .ok_or_else(|| SourceError::Other("List is empty".to_owned()))?
            .attributes;
        let mut list: Vec<&ChapterInListDto> = attributes
            .chapters
            .as_ref()
            .ok_or_else(|| SourceError::Other("Chapters is missing".to_owned()))?
            .iter()
            .collect();
        list.sort_by(|left, right| right.chapter.total_cmp(&left.chapter));
        let chapters = list
            .into_iter()
            .map(|chapter| to_schapter(chapter, &slug, &attributes))
            .collect();
        let mut details = to_manga(&attributes);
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
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(chapter_web_url(&chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let parts: Vec<&str> = chapter.url.split('#').collect();
        let slug = parts
            .first()
            .copied()
            .ok_or_else(|| SourceError::Other("missing chapter slug".to_owned()))?;
        let chapter_id = parts
            .get(2)
            .ok_or_else(|| SourceError::Other("missing chapter id".to_owned()))?
            .parse::<i64>()
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let url = query_url(
            &Self::mangas_url(),
            &[
                pair("filters[slug][$eq]", slug),
                pair("populate[Chapters][populate]", "*"),
            ],
        );
        let attributes = self
            .get_json(url)
            .await?
            .data
            .into_iter()
            .next()
            .ok_or_else(|| SourceError::Other("List is empty".to_owned()))?
            .attributes;
        let chapter_data = attributes
            .chapters
            .as_ref()
            .and_then(|chapters| chapters.iter().find(|candidate| candidate.id == chapter_id))
            .ok_or_else(|| SourceError::Other("Chapter not found".to_owned()))?;
        let Some(pages) = chapter_data.pages.as_ref() else {
            return Err(SourceError::Other("Pages is missing".to_owned()));
        };
        let mut urls: Vec<&str> = pages
            .data
            .iter()
            .map(|page| page.attributes.url.as_str())
            .collect();
        urls.sort_unstable();
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{BASE_URL}/backend{url}")),
                music_key: None,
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
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))?;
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

fn selected_state(filters: &[FilterChange], position: i32) -> Option<usize> {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

fn category_selection(filters: &[FilterChange]) -> Vec<usize> {
    let mut selected = Vec::new();
    for change in filters {
        if change.position != CATEGORY_POSITION {
            continue;
        }
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        if inner.check_box_state != Some(true) {
            continue;
        }
        if let Ok(index) = usize::try_from(inner.position) {
            selected.push(index);
        }
    }
    selected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_urls_encode_like_a_form() {
        assert_eq!(
            query_url(
                "https://hyakuro.net/backend/api/mangas",
                &[
                    pair("filters[slug][$eq]", "a-b"),
                    pair("populate", "Cover,Chapters"),
                ],
            ),
            "https://hyakuro.net/backend/api/mangas?filters%5Bslug%5D%5B%24eq%5D=a-b&populate=Cover%2CChapters"
        );
    }

    #[test]
    fn chapter_numbers_drop_the_zero_fraction() {
        assert_eq!(chapter_number_text(1.0), "1");
        assert_eq!(chapter_number_text(1.5), "1.5");
        assert_eq!(chapter_number_text(12.25), "12.25");
        assert_eq!(float_text(1.0), "1.0");
        assert_eq!(float_text(1.5), "1.5");
    }

    #[test]
    fn chapter_urls_split_on_the_hash() {
        assert_eq!(
            chapter_web_url("some-series#2.0#42"),
            "https://hyakuro.net/manga/some-series/read/2.0/1"
        );
    }

    #[test]
    fn dates_use_the_vietnam_start_of_day() {
        assert_eq!(parse_date(Some("2024-02-01")), 1_706_720_400_000);
        assert_eq!(
            parse_date(Some("2024-02-01T21:00:00.000Z")),
            1_706_821_200_000
        );
        assert_eq!(parse_date(None), 0);
    }

    #[test]
    fn names_follow_the_oneshot_flag() {
        let chapter = ChapterInListDto {
            id: 1,
            chapter: 1.0,
            title: None,
            translated_on: None,
            pages: None,
        };
        assert_eq!(chapter_name(&chapter, Some(true), "1"), "Oneshot");
        assert_eq!(chapter_name(&chapter, Some(false), "1"), "Chapter 1");
        assert_eq!(chapter_name(&chapter, None, "1"), "Chapter 1");
    }
}
