mod dto;
mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Serialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;

use crate::dto::{
    ApiResponseDto, ChapterDetailsDto, ChapterDto, LatestChapterDto, MediaDetailsDto,
    MediaTitleDto, PaginationMetaDto, SearchMediaDto,
};
use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://taiyo.moe";
const API_URL: &str = "https://api.taiyo.moe";
const SOURCE_ID: i64 = 7_387_610_647_818_309_943;

const DEFAULT_CONTENT_RATINGS: [&str; 3] = ["NORMAL", "SUGGESTIVE", "NSFW"];
const ALL_CONTENT_RATINGS: [&str; 4] = ["NORMAL", "SUGGESTIVE", "NSFW", "NSFL"];
const CONTENT_RATING_VALUES: [(&str, &str); 4] = [
    ("Seguro (Normal)", "NORMAL"),
    ("Sugestivo", "SUGGESTIVE"),
    ("NSFW (+18)", "NSFW"),
    ("NSFL", "NSFL"),
];
const TYPE_VALUES: [(&str, &str); 5] = [
    ("Mangá", "MANGA"),
    ("Manhwa", "MANHWA"),
    ("Manhua", "MANHUA"),
    ("Light Novel", "LIGHT_NOVEL"),
    ("Outro", "OTHER"),
];
const STATUS_VALUES: [(&str, &str); 5] = [
    ("Em lançamento", "RELEASING"),
    ("Finalizado", "FINISHED"),
    ("Não lançado", "NOT_YET_RELEASED"),
    ("Hiato", "HIATUS"),
    ("Cancelado", "CANCELLED"),
];
const DEMOGRAPHY_VALUES: [(&str, &str); 4] = [
    ("Shounen", "SHOUNEN"),
    ("Shoujo", "SHOUJO"),
    ("Seinen", "SEINEN"),
    ("Josei", "JOSEI"),
];
const SORT_VALUES: [(&str, &str, &str); 5] = [
    ("Popularidade", "libraryCount", "desc"),
    ("Atualizados recentemente", "updatedAt", "desc"),
    ("Adicionados recentemente", "createdAt", "desc"),
    ("Mais capítulos", "chapterCount", "desc"),
    ("Título (A-Z)", "mainTitle", "asc"),
];

const UNKNOWN_STATUS: i32 = 0;
const ONGOING_STATUS: i32 = 1;
const COMPLETED_STATUS: i32 = 2;
const CANCELLED_STATUS: i32 = 5;
const ON_HIATUS_STATUS: i32 = 6;

const TAG_TRANSLATIONS: [(&str, &str); 30] = [
    ("ACTION", "Ação"),
    ("ADVENTURE", "Aventura"),
    ("COMEDY", "Comédia"),
    ("DRAMA", "Drama"),
    ("ECCHI", "Ecchi"),
    ("FANTASY", "Fantasia"),
    ("HENTAI", "Hentai"),
    ("HORROR", "Horror"),
    ("MAHOU_SHOUJO", "Mahou Shoujo"),
    ("MECHA", "Mecha"),
    ("MUSIC", "Música"),
    ("MYSTERY", "Mistério"),
    ("PSYCHOLOGICAL", "Psicológico"),
    ("ROMANCE", "Romance"),
    ("SCI_FI", "Sci-fi"),
    ("SLICE_OF_LIFE", "Slice of Life"),
    ("SPORTS", "Esportes"),
    ("SUPERNATURAL", "Sobrenatural"),
    ("THRILLER", "Thriller"),
    ("LONG_STRIP", "Webtoon"),
    ("FULL_COLOR", "Colorido"),
    ("ISEKAI", "Isekai"),
    ("REINCARNATION", "Reencarnação"),
    ("TIME_MANIPULATION", "Viagem no Tempo"),
    ("OFFICE", "Escritório"),
    ("SCHOOL_LIFE", "Vida Escolar"),
    ("MARTIAL_ARTS", "Artes Marciais"),
    ("HAREM", "Harém"),
    ("HISTORICAL", "Histórico"),
    ("TRAGEDY", "Tragédia"),
];

pub struct Taiyo {
    info: SourceInfo,
    net: Net,
}

#[derive(Serialize)]
struct SearchRequestDto<'a> {
    page: i32,
    #[serde(rename = "perPage")]
    per_page: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    q: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sort: Option<Vec<SortOptionDto>>,
    filter: SearchFilterDto,
}

#[derive(Serialize)]
struct SortOptionDto {
    field: &'static str,
    order: &'static str,
}

#[derive(Serialize)]
struct SearchFilterDto {
    #[serde(rename = "contentRating")]
    content_rating: FilterInDto,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "type")]
    kind: Option<FilterInDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<FilterInDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    demography: Option<FilterInDto>,
}

#[derive(Serialize)]
struct FilterInDto {
    #[serde(rename = "in")]
    inside: Vec<String>,
}

#[derive(Default)]
struct SearchState {
    sort: usize,
    ratings: Vec<String>,
    types: Vec<String>,
    statuses: Vec<String>,
    demographies: Vec<String>,
}

impl SearchState {
    fn from_changes(changes: &[FilterChange]) -> Self {
        let mut state = Self::default();
        for change in changes {
            match change.position {
                1 => {
                    if let Some(sort) = change.sort_state
                        && let Ok(index) = usize::try_from(sort.index)
                        && index < SORT_VALUES.len()
                    {
                        state.sort = index;
                    }
                }
                2 => collect_checks(&mut state.ratings, change),
                3 => collect_checks(&mut state.types, change),
                4 => collect_checks(&mut state.statuses, change),
                5 => collect_checks(&mut state.demographies, change),
                _ => {}
            }
        }
        state
    }

    fn request<'a>(&self, page: i32, query: &'a str) -> SearchRequestDto<'a> {
        let trimmed = query.trim();
        let q = (!trimmed.is_empty()).then_some(trimmed);
        let sort = if q.is_some() {
            None
        } else {
            SORT_VALUES
                .get(self.sort)
                .map(|(_, field, order)| vec![SortOptionDto { field, order }])
        };
        let ratings = if self.ratings.is_empty() {
            DEFAULT_CONTENT_RATINGS.map(str::to_owned).to_vec()
        } else {
            self.ratings.clone()
        };
        SearchRequestDto {
            page,
            per_page: 24,
            q,
            sort,
            filter: SearchFilterDto {
                content_rating: FilterInDto { inside: ratings },
                kind: filter_in(&self.types),
                status: filter_in(&self.statuses),
                demography: filter_in(&self.demographies),
            },
        }
    }
}

fn filter_in(values: &[String]) -> Option<FilterInDto> {
    if values.is_empty() {
        None
    } else {
        Some(FilterInDto {
            inside: values.to_vec(),
        })
    }
}

fn collect_checks(slot: &mut Vec<String>, change: &FilterChange) {
    let Some(inner) = change.group_change.as_deref() else {
        return;
    };
    let Ok(position) = usize::try_from(inner.position) else {
        return;
    };
    let values: &[(&str, &str)] = match change.position {
        2 => &CONTENT_RATING_VALUES,
        3 => &TYPE_VALUES,
        4 => &STATUS_VALUES,
        5 => &DEMOGRAPHY_VALUES,
        _ => return,
    };
    let Some((_, value)) = values.get(position) else {
        return;
    };
    if inner.check_box_state == Some(true) {
        if !slot.iter().any(|item| item == value) {
            slot.push((*value).to_owned());
        }
    } else {
        slot.retain(|item| item != value);
    }
}

impl Taiyo {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Taiyō".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: "Taiyō (PT-BR)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<ApiResponseDto<T>, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn search_page(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let state = SearchState::from_changes(changes);
        let body = serde_json::to_string(&state.request(page, query))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let request = Request::post(format!("{API_URL}/medias/search"), body.into_bytes())
            .header("Content-Type", "application/json");
        let response = self.net.send(request).await?.success()?;
        let result: ApiResponseDto<Vec<SearchMediaDto>> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mangas = result
            .data
            .iter()
            .map(|item| SManga {
                url: format!("/media/{}", item.id),
                title: item
                    .main_title
                    .as_ref()
                    .map(|main| main.title.clone())
                    .or_else(|| item.titles.first().cloned()),
                thumbnail_url: item.cover_url.clone(),
                ..SManga::default()
            })
            .collect::<Vec<_>>();
        let has_next_page = result
            .meta
            .as_ref()
            .map_or(!mangas.is_empty(), PaginationMetaDto::has_next_page);
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn fetch_details(&self, id: &str) -> Result<SManga, SourceError> {
        let media: MediaDetailsDto = self.get_json(format!("{API_URL}/medias/{id}")).await?.data;
        let title = media
            .titles
            .iter()
            .find(|title| title.is_main_title)
            .map(|title| title.title.clone())
            .or_else(|| {
                media
                    .titles
                    .iter()
                    .find(|title| title.language == "pt_br")
                    .map(|title| title.title.clone())
            })
            .or_else(|| {
                media
                    .titles
                    .iter()
                    .find(|title| title.language == "en")
                    .map(|title| title.title.clone())
            })
            .or_else(|| highest_priority(&media.titles))
            .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
        let thumbnail = media
            .covers
            .iter()
            .find(|cover| cover.is_main_cover)
            .or_else(|| media.covers.first())
            .map(|cover| cover.url.clone());
        let author = staff_names(&media, "AUTHOR");
        let artist = staff_names(&media, "ARTIST");
        let genre = media
            .tags
            .iter()
            .filter(|tag| !tag.is_spoiler)
            .map(|tag| format_tag_name(&tag.key))
            .collect::<Vec<_>>()
            .join(", ");
        let status = match media.status.as_deref().unwrap_or_default() {
            "FINISHED" => COMPLETED_STATUS,
            "RELEASING" => ONGOING_STATUS,
            "HIATUS" => ON_HIATUS_STATUS,
            "CANCELLED" => CANCELLED_STATUS,
            _ => UNKNOWN_STATUS,
        };
        let synopsis = synopsis_text(media.synopsis.as_ref());
        let alt_titles = media
            .titles
            .iter()
            .filter(|item| item.title != title)
            .map(|item| {
                let code = item.language.split('_').next().unwrap_or_default();
                format!("{}: {}", language_name(code), item.title)
            })
            .collect::<Vec<_>>();
        let mut builder = MarkdownDescription::new();
        builder.description(synopsis.as_deref());
        builder.alt_titles(&alt_titles, "Alternative Names");
        Ok(SManga {
            url: format!("/media/{}", media.id),
            title: Some(title),
            thumbnail_url: thumbnail,
            author,
            artist,
            alt_titles,
            genres: genre.split(", ").map(str::to_owned).collect(),
            genre: Some(genre),
            status,
            description: builder.build(),
            initialized: true,
            ..SManga::default()
        })
    }

    async fn fetch_chapters(&self, id: &str) -> Result<Vec<SChapter>, SourceError> {
        let mut page = 1;
        let mut chapters = Vec::new();
        loop {
            let url = format!(
                "{API_URL}/medias/{id}/chapters?page={page}&perPage=100&contentRating={}",
                query_encode(&ALL_CONTENT_RATINGS.join(","))
            );
            let parsed: ApiResponseDto<Vec<ChapterDto>> = self.get_json(url).await?;
            for item in parsed
                .data
                .iter()
                .filter(|item| !item.is_external && item.language.eq_ignore_ascii_case("pt_br"))
            {
                chapters.push((item.number, to_chapter(item)));
            }
            let has_next = parsed
                .meta
                .as_ref()
                .is_some_and(PaginationMetaDto::has_next_page);
            page += 1;
            if !has_next {
                break;
            }
        }
        chapters.sort_by(|left, right| right.0.total_cmp(&left.0));
        Ok(chapters.into_iter().map(|(_, chapter)| chapter).collect())
    }
}

fn highest_priority(titles: &[MediaTitleDto]) -> Option<String> {
    let mut best: Option<(&MediaTitleDto, i32)> = None;
    for title in titles {
        if best.is_none_or(|(_, priority)| priority < title.priority) {
            best = Some((title, title.priority));
        }
    }
    best.map(|(title, _)| title.title.clone())
}

fn staff_names(media: &MediaDetailsDto, role: &str) -> Option<String> {
    let names = media
        .staffs
        .iter()
        .filter(|staff| staff.role.eq_ignore_ascii_case(role))
        .map(|staff| staff.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    if names.trim().is_empty() {
        None
    } else {
        Some(names)
    }
}

fn synopsis_text(
    synopsis: Option<&std::collections::HashMap<String, Option<String>>>,
) -> Option<String> {
    let synopsis = synopsis?;
    if let Some(value) = synopsis.get("pt_br").and_then(|value| value.as_deref())
        && !value.trim().is_empty()
    {
        return Some(value.to_owned());
    }
    if let Some(value) = synopsis.get("en").and_then(|value| value.as_deref())
        && !value.trim().is_empty()
    {
        return Some(value.to_owned());
    }
    synopsis
        .values()
        .flatten()
        .find(|value| !value.trim().is_empty())
        .cloned()
}

fn capitalize_first(text: &str) -> String {
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    first.to_uppercase().collect::<String>() + chars.as_str()
}

fn language_name(code: &str) -> String {
    let name = match code {
        "pt" => "português",
        "en" => "inglês",
        "es" => "espanhol",
        "fr" => "francês",
        "de" => "alemão",
        "it" => "italiano",
        "ja" => "japonês",
        "ko" => "coreano",
        "zh" => "chinês",
        "ru" => "russo",
        "uk" => "ucraniano",
        "pl" => "polonês",
        "tr" => "turco",
        "id" => "indonésio",
        "th" => "tailandês",
        "vi" => "vietnamita",
        "ar" => "árabe",
        "bn" => "bengali",
        "hi" => "híndi",
        "uz" => "uzbeque",
        "ms" => "malaio",
        "nl" => "holandês",
        "hu" => "húngaro",
        "cs" => "tcheco",
        "ro" => "romeno",
        "sv" => "sueco",
        "da" => "dinamarquês",
        "fi" => "finlandês",
        "no" => "norueguês",
        "el" => "grego",
        "he" => "hebraico",
        "fa" => "persa",
        other => other,
    };
    capitalize_first(name)
}

fn format_tag_name(key: &str) -> String {
    TAG_TRANSLATIONS
        .iter()
        .find(|(name, _)| *name == key)
        .map_or_else(
            || capitalize_first(&key.to_lowercase().replace('_', " ")),
            |(_, label)| (*label).to_owned(),
        )
}

fn query_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if !(0x20..0x7f).contains(&byte) || b" \"'<>#&=%,".contains(&byte) {
            let _formatted = write!(out, "%{byte:02X}");
        } else {
            out.push(char::from(byte));
        }
    }
    out
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "SChapter.chapter_number is f32 (ADR-010)"
)]
fn chapter_number(value: f64) -> f32 {
    value as f32
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "whole chapter numbers are small integers"
)]
fn number_text(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

fn to_chapter(item: &ChapterDto) -> SChapter {
    let mut name = String::new();
    if let Some(volume) = item.volume.as_deref().filter(|v| !v.trim().is_empty()) {
        let _formatted = write!(name, "Vol.{volume} ");
    }
    let _formatted = write!(name, "Cap.{}", number_text(item.number));
    if let Some(title) = item
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        let _formatted = write!(name, " - {title}");
    }
    let groups = item
        .groups
        .iter()
        .map(|group| group.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let scanlator = if groups.trim().is_empty() {
        item.uploader
            .as_ref()
            .and_then(crate::dto::UploaderDto::best_name)
            .map_or_else(|| "Sem grupo".to_owned(), |name| format!("@{name}"))
    } else {
        groups
    };
    SChapter {
        url: format!("/chapter/{}/1", item.id),
        name,
        number: Some(ext_common::metadata::chapter_number_string(item.number)),
        volume: item
            .volume
            .as_deref()
            .and_then(|v| v.parse::<i32>().ok())
            .map(|v| v.to_string()),
        scanlators: vec![scanlator.clone()],
        chapter_number: chapter_number(item.number),
        scanlator: Some(scanlator),
        date_upload: item
            .created_at
            .as_deref()
            .and_then(parse_instant)
            .unwrap_or(0),
        memo: Map::new(),
        ..Default::default()
    }
}

fn parse_instant(raw: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|when| when.timestamp_millis())
}

fn check_box_group(name: &str, values: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: values
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

#[must_use]
pub fn build_filters() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "Filtros de busca".to_owned(),
        },
        Filter::Sort {
            name: "Ordenar por".to_owned(),
            values: SORT_VALUES
                .iter()
                .map(|(label, _, _)| (*label).to_owned())
                .collect(),
            default: Some(SortSelection {
                index: 0,
                ascending: false,
            }),
        },
        check_box_group("Classificação indicativa", &CONTENT_RATING_VALUES),
        check_box_group("Tipo", &TYPE_VALUES),
        check_box_group("Status", &STATUS_VALUES),
        check_box_group("Demografia", &DEMOGRAPHY_VALUES),
    ]
}

#[async_trait]
impl Source for Taiyo {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters())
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
        self.search_page(page, "", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let allowed = query_encode(&DEFAULT_CONTENT_RATINGS.join(","));
        let url = format!(
            "{API_URL}/chapters/latest?page={page}&perPage=100&contentRating={allowed}&language=pt_br"
        );
        let result: ApiResponseDto<Vec<LatestChapterDto>> = self.get_json(url).await?;
        let mut seen = std::collections::HashSet::new();
        let mangas = result
            .data
            .iter()
            .filter(|item| item.language.eq_ignore_ascii_case("pt_br"))
            .filter(|item| seen.insert(item.media_id.clone()))
            .map(|item| SManga {
                url: format!("/media/{}", item.media_id),
                title: Some(item.media_title.clone()),
                thumbnail_url: item.media_cover_url.clone(),
                ..SManga::default()
            })
            .collect();
        let has_next_page = result
            .meta
            .as_ref()
            .is_some_and(PaginationMetaDto::has_next_page);
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.search_page(page, query, filters).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = manga
            .url
            .rsplit_once("/media/")
            .map_or(manga.url.as_str(), |(_, id)| id)
            .trim_end_matches('/')
            .to_owned();
        let updated = if fetch_details {
            self.fetch_details(&id).await?
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            self.fetch_chapters(&id).await?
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
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let id = chapter
            .url
            .rsplit_once("/chapter/")
            .map_or(chapter.url.as_str(), |(_, rest)| rest)
            .split('/')
            .next()
            .unwrap_or_default();
        let details: ChapterDetailsDto = self
            .get_json(format!("{API_URL}/chapters/{id}"))
            .await?
            .data;
        Ok(details
            .pages
            .iter()
            .enumerate()
            .map(|(index, item)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(item.url.clone()),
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
        let fetched = self
            .net
            .send(Request::get(&url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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
    fn search_body_matches_the_recorded_shape() {
        let state = SearchState::default();
        let body = serde_json::to_string(&state.request(1, "love")).unwrap();
        assert_eq!(
            body,
            r#"{"page":1,"perPage":24,"q":"love","filter":{"contentRating":{"in":["NORMAL","SUGGESTIVE","NSFW"]}}}"#
        );
        let body = serde_json::to_string(&state.request(1, "")).unwrap();
        assert_eq!(
            body,
            r#"{"page":1,"perPage":24,"sort":[{"field":"libraryCount","order":"desc"}],"filter":{"contentRating":{"in":["NORMAL","SUGGESTIVE","NSFW"]}}}"#
        );
    }

    #[test]
    fn tag_names_use_the_translation_table() {
        assert_eq!(format_tag_name("REINCARNATION"), "Reencarnação");
        assert_eq!(format_tag_name("FULL_COLOR"), "Colorido");
        assert_eq!(format_tag_name("DEMONS"), "Demons");
        assert_eq!(format_tag_name("SCHOOL_LIFE_X"), "School life x");
    }

    #[test]
    fn language_names_are_portuguese_and_capitalised() {
        assert_eq!(language_name("pt"), "Português");
        assert_eq!(language_name("en"), "Inglês");
        assert_eq!(language_name("zh"), "Chinês");
        assert_eq!(language_name("xx"), "Xx");
    }

    #[test]
    fn chapter_names_follow_the_kotlin_template() {
        let item = ChapterDto {
            id: "abc".to_owned(),
            number: 250.0,
            volume: None,
            title: None,
            language: "pt_br".to_owned(),
            created_at: Some("2026-11-24T09:39:54.568Z".to_owned()),
            is_external: false,
            groups: Vec::new(),
            uploader: None,
        };
        let chapter = to_chapter(&item);
        assert_eq!(chapter.name, "Cap.250");
        assert_eq!(chapter.url, "/chapter/abc/1");
        assert_eq!(chapter.scanlator.as_deref(), Some("Sem grupo"));
        assert_eq!(chapter.date_upload, 1_795_513_194_568);
    }

    #[test]
    fn chapter_volumes_and_titles_are_appended() {
        let item = ChapterDto {
            id: "abc".to_owned(),
            number: 10.5,
            volume: Some("2".to_owned()),
            title: Some("  Extra  ".to_owned()),
            language: "pt_br".to_owned(),
            created_at: None,
            is_external: false,
            groups: vec![crate::dto::ScanGroupDto {
                name: "MediocreScans".to_owned(),
            }],
            uploader: None,
        };
        let chapter = to_chapter(&item);
        assert_eq!(chapter.name, "Vol.2 Cap.10.5 - Extra");
        assert_eq!(chapter.scanlator.as_deref(), Some("MediocreScans"));
    }

    #[test]
    fn pagination_uses_the_computed_total() {
        let meta = PaginationMetaDto {
            page: 2,
            per_page: 24,
            total: 100,
        };
        assert!(meta.has_next_page());
        let meta = PaginationMetaDto {
            page: 5,
            per_page: 24,
            total: 100,
        };
        assert!(!meta.has_next_page());
    }
}
