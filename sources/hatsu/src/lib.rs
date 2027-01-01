#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;

use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://new.hatsu.to";
const SOURCE_ID: i64 = 1_840_452_132_329_278_534;
const PAGE_SIZE: i32 = 24;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Populer", "popular"),
    ("Update", "updated"),
    ("Judul", "title"),
    ("Baru Ditambah", "created"),
];

const TYPE_OPTIONS: &[(&str, &str)] = &[
    ("Semua", ""),
    ("Manga", "MANGA"),
    ("Manhwa", "MANHWA"),
    ("Manhua", "MANHUA"),
];

const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Semua", ""),
    ("Ongoing", "ONGOING"),
    ("Tamat", "COMPLETED"),
];

#[derive(Deserialize)]
struct ResponseDto<T> {
    success: bool,
    message: Option<String>,
    data: Option<T>,
}

#[derive(Deserialize)]
struct SearchDto {
    mangas: Vec<MangaItemDto>,
    total: i32,
}

#[derive(Deserialize)]
struct ProjectDto {
    project: Vec<MangaItemDto>,
    total: i32,
}

#[derive(Deserialize)]
struct MangaItemDto {
    title: String,
    slug: String,
    #[serde(rename = "featuredImage")]
    featured_image: Option<String>,
}

#[derive(Deserialize)]
struct MangaDetailDto {
    title: String,
    slug: String,
    description: Option<String>,
    status: Option<String>,
    #[serde(rename = "type")]
    manga_type: Option<String>,
    #[serde(rename = "featuredImage")]
    featured_image: Option<String>,
    metadata: Option<MetadataDto>,
    chapters: ChapterListDto,
}

#[derive(Deserialize, Default)]
struct MetadataDto {
    #[serde(rename = "alternateTitles", default)]
    alternate_titles: Vec<String>,
    #[serde(default)]
    genre: Vec<NamedDto>,
    #[serde(default)]
    author: Vec<NamedDto>,
    #[serde(default)]
    artist: Vec<NamedDto>,
    score: Option<f64>,
}

#[derive(Deserialize)]
struct NamedDto {
    name: String,
}

#[derive(Deserialize)]
struct ChapterListDto {
    chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
struct ChapterDto {
    number: f64,
    #[serde(rename = "createdAt")]
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct ChapterPagesDto {
    medias: Vec<MediaDto>,
}

#[derive(Deserialize)]
struct MediaDto {
    #[serde(rename = "filePath")]
    file_path: String,
    #[serde(rename = "pageNumber")]
    page_number: i32,
}

pub struct Hatsu {
    info: SourceInfo,
    net: Net,
}

impl Hatsu {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Hatsu".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Hatsu ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_data<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        parse_data(&response.body)
    }

    async fn search_library(&self, page: i32, extra: &[String]) -> Result<MangasPage, SourceError> {
        let mut url = format!("{BASE_URL}/api/public/library/search?page={page}&limit={PAGE_SIZE}");
        for param in extra {
            url.push('&');
            url.push_str(param);
        }
        let data: SearchDto = self.get_data(url).await?;
        Ok(MangasPage {
            mangas: data.mangas.iter().map(manga_item).collect(),
            has_next_page: page * PAGE_SIZE < data.total,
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

fn parse_data<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, SourceError> {
    let response: ResponseDto<T> =
        serde_json::from_slice(body).map_err(|error| SourceError::Other(error.to_string()))?;
    let message = response
        .message
        .filter(|message| !message.trim().is_empty())
        .unwrap_or_else(|| "Request failed".to_owned());
    match (response.success, response.data) {
        (true, Some(data)) => Ok(data),
        _ => Err(SourceError::Other(message)),
    }
}

fn manga_item(item: &MangaItemDto) -> SManga {
    SManga {
        url: item.slug.clone(),
        title: Some(item.title.clone()),
        thumbnail_url: item.featured_image.clone(),
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..SManga::default()
    }
}

fn detail_manga(detail: &MangaDetailDto) -> SManga {
    let metadata = detail.metadata.as_ref();
    let join = |values: &[NamedDto]| -> String {
        values
            .iter()
            .map(|value| value.name.clone())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let score = metadata
        .and_then(|metadata| metadata.score)
        .filter(|score| *score > 0.0);
    let type_label = detail
        .manga_type
        .as_deref()
        .map(|value| uppercase_first(&value.to_lowercase()));
    let alt_titles: Vec<&str> = metadata.map_or_else(Vec::new, |metadata| {
        metadata
            .alternate_titles
            .iter()
            .filter(|title| !title.eq_ignore_ascii_case(&detail.title))
            .map(String::as_str)
            .collect()
    });
    let description = MarkdownDescription::builder()
        .rating(score)
        .info(type_label.as_deref())
        .separator()
        .description_html(detail.description.as_deref())
        .alt_titles(alt_titles.iter().copied())
        .build();
    SManga {
        url: detail.slug.clone(),
        title: Some(detail.title.clone()),
        thumbnail_url: detail.featured_image.clone(),
        description,
        author: metadata.map(|metadata| join(&metadata.author)),
        artist: metadata.map(|metadata| join(&metadata.artist)),
        alt_titles: alt_titles.into_iter().map(str::to_owned).collect(),
        original_language: detail
            .manga_type
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned),
        rating: score.and_then(|v| ext_common::metadata::rating_from_scale(v, 10.0, None)),
        genres: metadata
            .into_iter()
            .flat_map(|m| m.genre.iter().map(|g| g.name.clone()))
            .collect(),
        genre: metadata.map(|metadata| join(&metadata.genre)),
        status: match detail.status.as_deref() {
            Some("ONGOING") => 1,
            Some("COMPLETED") => 2,
            Some("HIATUS") => 6,
            Some("CANCELLED") => 5,
            _ => 0,
        },
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn uppercase_first(value: &str) -> String {
    let mut chars = value.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().collect::<String>() + chars.as_str()
    })
}

fn chapter_entry(detail: &ChapterDto, manga_slug: &str) -> SChapter {
    let number = detail.number.to_string().replace(".0", "");
    SChapter {
        url: format!("/manga/{manga_slug}/chapter-{number}"),
        name: format!("Chapter {number}"),
        number: Some(ext_common::metadata::chapter_number_string(detail.number)),
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "The legacy chapter number is f32"
        )]
        chapter_number: detail.number as f32,
        scanlator: None,
        date_upload: detail
            .created_at
            .as_deref()
            .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
            .map_or(0, |date| date.timestamp_millis()),
        memo: Map::new(),
        ..Default::default()
    }
}

fn sort_selection(changes: &[FilterChange]) -> SortSelection {
    changes
        .iter()
        .rev()
        .find(|change| change.position == 0)
        .and_then(|change| change.sort_state)
        .unwrap_or(SortSelection {
            index: 0,
            ascending: false,
        })
}

fn sort_params(changes: &[FilterChange]) -> Vec<String> {
    let selection = sort_selection(changes);
    let index = usize::try_from(selection.index).unwrap_or(0);
    let Some((_, value)) = SORT_OPTIONS.get(index) else {
        return Vec::new();
    };
    vec![
        format!("sortBy={value}"),
        format!("sort={}", if selection.ascending { "asc" } else { "desc" }),
    ]
}

fn select_param(
    changes: &[FilterChange],
    position: i32,
    parameter: &str,
    options: &[(&str, &str)],
) -> Option<String> {
    let index = changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    let (_, value) = options.get(index)?;
    (!value.is_empty()).then(|| format!("{parameter}={value}"))
}

fn query_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b' ' => out.push('+'),
            b'"' | b'\'' | b'<' | b'>' | b'#' | b'&' | b'=' | b'+' | b'%' => {
                push_encoded(&mut out, byte);
            }
            0x00..=0x1f | 0x7f..=0xff => push_encoded(&mut out, byte),
            _ => out.push(char::from(byte)),
        }
    }
    out
}

fn path_segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b' '
            | b'"'
            | b'<'
            | b'>'
            | b'^'
            | b'`'
            | b'{'
            | b'}'
            | b'|'
            | b'/'
            | b'\\'
            | b'?'
            | b'#'
            | b'+'
            | b'%'
            | 0x00..=0x1f
            | 0x7f..=0xff => push_encoded(&mut out, byte),
            _ => out.push(char::from(byte)),
        }
    }
    out
}

fn push_encoded(out: &mut String, byte: u8) {
    out.push('%');
    let _formatted = std::fmt::Write::write_fmt(out, format_args!("{byte:02X}"));
}

#[async_trait]
impl Source for Hatsu {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Sort {
                name: "Urutkan".to_owned(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: Some(SortSelection {
                    index: 0,
                    ascending: false,
                }),
            },
            Filter::Select {
                name: "Tipe".to_owned(),
                values: TYPE_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUS_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Project".to_owned(),
                values: ["Semua", "Project"]
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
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
        self.search_library(page, &["sortBy=popular".to_owned(), "sort=desc".to_owned()])
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_library(page, &["sortBy=updated".to_owned(), "sort=desc".to_owned()])
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let project = changes_select_state(filters, 3).unwrap_or(0) == 1;
        if project {
            let url = format!(
                "{BASE_URL}/api/public/manga/project?layout=vertical&page={page}&limit={PAGE_SIZE}"
            );
            let data: ProjectDto = self.get_data(url).await?;
            return Ok(MangasPage {
                mangas: data.project.iter().map(manga_item).collect(),
                has_next_page: page * PAGE_SIZE < data.total,
            });
        }
        let mut params = Vec::new();
        if !query.trim().is_empty() {
            params.push(format!("query={}", query_component(query.trim())));
        }
        params.extend(sort_params(filters));
        params.extend(select_param(filters, 1, "type", TYPE_OPTIONS));
        params.extend(select_param(filters, 2, "status", STATUS_OPTIONS));
        self.search_library(page, &params).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}/api/public/manga/{}", path_segment(&manga.url));
        let detail: MangaDetailDto = self.get_data(url).await?;
        let mut details = detail_manga(&detail);
        details.initialized = true;
        Ok(MangaUpdate {
            chapters: detail
                .chapters
                .chapters
                .iter()
                .map(|chapter| chapter_entry(chapter, &manga.url))
                .collect(),
            manga: details,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/manga/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let slug = chapter
            .url
            .split_once("/manga/")
            .map_or(chapter.url.as_str(), |(_, rest)| rest);
        let slug = slug.rsplit_once("/chapter-").map_or(slug, |(slug, _)| slug);
        let number = chapter
            .url
            .rsplit_once("/chapter-")
            .map_or(String::new(), |(_, number)| number.to_owned());
        let url = format!(
            "{BASE_URL}/api/public/chapter/{}?mangaSlug={}",
            path_segment(&number),
            query_component(slug)
        );
        let data: ChapterPagesDto = self.get_data(url).await?;
        let mut medias = data.medias;
        medias.sort_by_key(|media| media.page_number);
        Ok(medias
            .into_iter()
            .enumerate()
            .map(|(index, media)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(media.file_path),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Page has no image url".to_owned()))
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
        if let Some(progress) = progress {
            let _progress_sent = progress.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn changes_select_state(changes: &[FilterChange], position: i32) -> Option<i32> {
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn builds_search_urls_in_the_original_order() {
        let params = sort_params(&[]);
        assert_eq!(params, vec!["sortBy=popular", "sort=desc"]);
        let ascending = FilterChange {
            position: 0,
            sort_state: Some(SortSelection {
                index: 2,
                ascending: true,
            }),
            ..FilterChange::default()
        };
        assert_eq!(sort_params(&[ascending]), vec!["sortBy=title", "sort=asc"]);
        assert_eq!(select_param(&[], 1, "type", TYPE_OPTIONS), None);
    }

    #[test]
    fn parses_failed_responses_as_errors() {
        let body = br#"{"success":false,"message":"Manga not found","data":null}"#;
        let error = parse_data::<Value>(body).unwrap_err();
        assert!(error.to_string().contains("Manga not found"));
        let body = br#"{"success":true,"data":{"x":1}}"#;
        assert!(parse_data::<Value>(body).is_ok());
    }

    #[test]
    fn chapter_names_drop_the_trailing_zero() {
        let entry = ChapterDto {
            number: 3910.0,
            created_at: Some("2026-11-09T13:00:00.277Z".to_owned()),
        };
        let converted = chapter_entry(&entry, "martial-peak");
        assert_eq!(converted.name, "Chapter 3910");
        assert_eq!(converted.url, "/manga/martial-peak/chapter-3910");
        assert_eq!(converted.date_upload, 1_794_229_200_277);
    }

    #[test]
    fn encodes_path_segments_like_okhttp() {
        assert_eq!(path_segment("martial-peak"), "martial-peak");
        assert_eq!(path_segment("/zzzz-missing"), "%2Fzzzz-missing");
    }
}
