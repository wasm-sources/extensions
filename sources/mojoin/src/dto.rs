use std::collections::HashSet;

use chrono::{FixedOffset, NaiveDateTime, TimeZone};
use ext_common::api::{
    ChapterStats, ChapterThumbnail, ContentAccess, ContentRating, ExtraInfo, MangaStats,
    MangasPage, Page, SChapter, SManga, STATUS_COMPLETED, STATUS_ON_HIATUS, STATUS_ONGOING,
    STATUS_UNKNOWN, SourceError, UpdateStrategy,
};
use ext_common::markdown::html_to_markdown;
use ext_common::metadata::chapter_number_string;
use serde::Deserialize;
use serde_json::{Map, Value};

const BASE_URL: &str = "https://mojoin.com";
const TAIPEI_OFFSET_SECS: i32 = 8 * 3600;
const COMPLETED_TERMS: [&str; 5] = ["完結", "Completed", "連載終了", "かんけつ", "End of Season"];
const ON_HIATUS_TERMS: [&str; 3] = ["休更", "暫停", "休刊"];
const ONGOING_TERMS: [&str; 3] = ["更新", "Updated", "每週"];

#[derive(Deserialize)]
pub(crate) struct DataDto<T> {
    pub(crate) data: T,
}

#[derive(Deserialize)]
pub(crate) struct RankingDto {
    pop: Vec<MangaDto>,
}

impl RankingDto {
    pub(crate) fn into_mangas_page(self) -> MangasPage {
        MangasPage {
            mangas: self.pop.into_iter().map(MangaDto::into_smanga).collect(),
            has_next_page: false,
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct MangaListDto {
    last_page: i32,
    data: Vec<MangaDto>,
}

impl MangaListDto {
    pub(crate) fn into_mangas_page(self, page: i32) -> MangasPage {
        MangasPage {
            mangas: self.data.into_iter().map(MangaDto::into_smanga).collect(),
            has_next_page: page < self.last_page,
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum IdValue {
    Int(i64),
    Str(String),
}

impl IdValue {
    fn into_string(self) -> String {
        match self {
            Self::Int(value) => value.to_string(),
            Self::Str(value) => value,
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct MangaDto {
    id: IdValue,
    name: String,
    cover: String,
    small_cover: Option<String>,
}

impl MangaDto {
    pub(crate) fn into_smanga(self) -> SManga {
        SManga {
            url: self.id.into_string(),
            title: Some(self.name),
            thumbnail_url: Some(self.small_cover.unwrap_or(self.cover)),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct MangaDetailsDto {
    name: String,
    cover: String,
    author: Vec<AuthorDto>,
    publisher: Vec<NameDto>,
    intro: String,
    display_update_at: String,
    is_pg: i32,
    #[serde(rename = "type")]
    kind: Vec<NameDto>,
    hash_tag: Vec<NameDto>,
    read: i64,
    like: i64,
}

#[derive(Deserialize)]
struct AuthorDto {
    penname: String,
}

#[derive(Deserialize)]
struct NameDto {
    name: String,
}

#[derive(Clone, Deserialize)]
pub(crate) struct GenreDto {
    pub(crate) id: i32,
    pub(crate) name: String,
}

impl MangaDetailsDto {
    pub(crate) fn into_smanga(self, id: &str) -> SManga {
        let author = self
            .author
            .iter()
            .map(|a| a.penname.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let status = parse_status(&self.display_update_at);
        let content_rating = match self.is_pg {
            1 => Some(ContentRating::Teen),
            2 => Some(ContentRating::Adults),
            _ => None,
        };
        let description = html_to_markdown(&self.intro, BASE_URL, false);
        let mut seen = HashSet::new();
        let genres: Vec<String> = self
            .kind
            .into_iter()
            .chain(self.hash_tag)
            .map(|item| item.name)
            .filter(|name| seen.insert(name.clone()))
            .collect();
        let publisher_value = self
            .publisher
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let extra_info = if publisher_value.is_empty() {
            Vec::new()
        } else {
            vec![ExtraInfo {
                label: "出版".to_owned(),
                value: publisher_value,
            }]
        };
        SManga {
            url: id.to_owned(),
            title: Some(self.name),
            thumbnail_url: Some(self.cover),
            author: (!author.is_empty()).then_some(author),
            description: (!description.is_empty()).then_some(description),
            status,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            content_rating,
            genres,
            extra_info,
            stats: MangaStats {
                views: Some(self.read),
                likes: Some(self.like),
                ..MangaStats::default()
            },
            ..SManga::default()
        }
    }
}

fn parse_status(schedule: &str) -> i32 {
    if schedule.contains("未完結") {
        STATUS_ONGOING
    } else if COMPLETED_TERMS.iter().any(|term| schedule.contains(term)) {
        STATUS_COMPLETED
    } else if ON_HIATUS_TERMS.iter().any(|term| schedule.contains(term)) {
        STATUS_ON_HIATUS
    } else if ONGOING_TERMS.iter().any(|term| schedule.contains(term)) {
        STATUS_ONGOING
    } else {
        STATUS_UNKNOWN
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterListDto {
    data: Vec<ChapterDto>,
}

impl ChapterListDto {
    pub(crate) fn into_schapters(self, comic_id: &str) -> Vec<SChapter> {
        self.data
            .into_iter()
            .rev()
            .map(|chapter| chapter.into_schapter(comic_id))
            .collect()
    }
}

#[derive(Deserialize)]
struct ChapterDto {
    customized_number: String,
    name: String,
    cover: String,
    publish_at: String,
    is_free: i32,
    like: i64,
    has_music_icon: i32,
}

impl ChapterDto {
    fn into_schapter(self, comic_id: &str) -> SChapter {
        let parsed = self.customized_number.parse::<f64>().ok();
        let (chapter_number, number) = match parsed {
            Some(num) => {
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_possible_truncation,
                    reason = "SChapter chapter_number is f32"
                )]
                let as_f32 = num as f32;
                (as_f32, Some(chapter_number_string(num)))
            }
            None => (-1.0, Some("nan".to_owned())),
        };
        let date_upload = parse_taipei_datetime(&self.publish_at);
        let mut memo = Map::new();
        memo.insert("comic".to_owned(), Value::String(comic_id.to_owned()));
        SChapter {
            url: self.customized_number,
            name: self.name.trim().to_owned(),
            chapter_number,
            date_upload,
            memo,
            thumbnail: ChapterThumbnail::clamped(self.cover, 1.0),
            number,
            content_access: if self.is_free == 1 {
                ContentAccess::Open
            } else {
                ContentAccess::Locked
            },
            stats: ChapterStats {
                likes: Some(self.like),
                ..ChapterStats::default()
            },
            has_music: self.has_music_icon == 1,
            ..SChapter::default()
        }
    }
}

fn parse_taipei_datetime(raw: &str) -> i64 {
    let Ok(naive) = NaiveDateTime::parse_from_str(raw.trim(), "%Y-%m-%d %H:%M:%S") else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(TAIPEI_OFFSET_SECS) else {
        return 0;
    };
    offset
        .from_local_datetime(&naive)
        .single()
        .map_or(0, |dt| dt.timestamp_millis())
}

#[derive(Deserialize)]
pub(crate) struct ChapterContentDto {
    message: String,
    data: ContentDto,
}

#[derive(Deserialize)]
struct ContentDto {
    content: Option<Vec<ImageDto>>,
    music_playlist: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct ImageDto {
    url: String,
    key: String,
}

impl ChapterContentDto {
    pub(crate) fn into_pages(self) -> Result<Vec<Page>, SourceError> {
        if self.message == "not_allowed_area" {
            return Err(SourceError::Other(
                "您所在的國家/地區尚不開放此部作品閱讀".to_owned(),
            ));
        }
        let track = self
            .data
            .music_playlist
            .and_then(|list| list.into_iter().next());
        let pages = self
            .data
            .content
            .unwrap_or_default()
            .into_iter()
            .enumerate()
            .filter_map(|(idx, image)| {
                let index = i32::try_from(idx).ok()?;
                Some(Page {
                    index,
                    url: String::new(),
                    image_url: Some(format!("{}#{}", image.url, image.key)),
                    music_key: track.clone(),
                })
            })
            .collect();
        Ok(pages)
    }
}
