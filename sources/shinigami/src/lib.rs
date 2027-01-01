mod dto;
mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::MangaStats;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo,
};
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use ext_common::{Net, Request};
use serde_json::Map;
use tokio::sync::mpsc::Sender;

use crate::dto::{
    ShinigamiBrowseDataDto, ShinigamiBrowseDto, ShinigamiChapterListDataDto,
    ShinigamiChapterListDto, ShinigamiMangaDetailDataDto, ShinigamiMangaDetailDto,
    ShinigamiPageListDto,
};
use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://s1.shinigami.mx";
const API_URL: &str = "https://api.shinigami.io";
const SOURCE_ID: i64 = 3_411_809_758_861_089_969;
const PAGE_SIZE: i32 = 30;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const MIGRATE_ERROR: &str = "Migrate dari Shinigami ke Shinigami (ekstensi yang sama)";

const UNKNOWN_STATUS: i32 = 0;
const ONGOING_STATUS: i32 = 1;
const COMPLETED_STATUS: i32 = 2;
const ON_HIATUS_STATUS: i32 = 6;

const SORT_VALUES: [&str; 5] = [
    "Latest Updates",
    "New Series",
    "Popularity",
    "Rating",
    "A-Z",
];
const STATUS_VALUES: [(&str, &str); 4] = [
    ("All", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Hiatus", "hiatus"),
];
const FORMAT_VALUES: [(&str, &str); 3] = [
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
];
const TYPE_VALUES: [(&str, &str); 2] = [("Project", "project"), ("Mirror", "mirror")];
const SUBFORMAT_VALUES: [(&str, &str); 4] = [
    ("Long Strip", "long-strip"),
    ("Web Comic", "web-comic"),
    ("Adaptation", "adaptation-2"),
    ("Full Color", "full-color"),
];
const CHAPTER_VALUES: [(&str, &str); 5] = [
    ("All", ""),
    ("10+", "10"),
    ("50+", "50"),
    ("100+", "100"),
    ("200+", "200"),
];

pub struct Shinigami {
    info: SourceInfo,
    net: Net,
}

impl Shinigami {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Shinigami".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: "Shinigami (ID)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn api_request(&self, url: String) -> Result<String, SourceError> {
        let request = Request::get(url)
            .header("Accept", "application/json")
            .header("DNT", "1")
            .header("Sec-GPC", "1");
        Ok(self.net.send(request).await?.success()?.text())
    }

    async fn api_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let body = self.api_request(url).await?;
        serde_json::from_str(&body).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn browse(&self, url: String) -> Result<MangasPage, SourceError> {
        let root: ShinigamiBrowseDto = self.api_json(url).await?;
        Ok(MangasPage {
            mangas: root.data.iter().map(to_smanga).collect(),
            has_next_page: root.meta.has_next,
        })
    }

    async fn fetch_details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let response: ShinigamiMangaDetailDto = self
            .api_json(format!("{API_URL}/v1/manga/detail/{}", manga.url))
            .await?;
        Ok(apply_details(manga.clone(), &response.data))
    }

    async fn fetch_chapters(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let mut url = format!("{API_URL}/v1/chapter/{}/list", manga.url);
            if let Some(cursor) = &cursor {
                url.push_str("?cursor=");
                url.push_str(&query_encode(cursor));
                url.push_str("&limit=100");
            } else {
                url.push_str("?limit=100");
            }
            let result: ShinigamiChapterListDto = self.api_json(url).await?;
            chapters.extend(result.chapter_list.iter().map(to_chapter));
            cursor = result
                .meta
                .next_cursor
                .filter(|cursor| !cursor.trim().is_empty());
            if !result.meta.has_next || cursor.is_none() {
                break;
            }
        }
        Ok(chapters)
    }
}

fn query_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if !(0x20..0x7f).contains(&byte) || b" \"'<>#&=%".contains(&byte) {
            let _formatted = write!(out, "%{byte:02X}");
        } else {
            out.push(char::from(byte));
        }
    }
    out
}

fn to_smanga(manga: &ShinigamiBrowseDataDto) -> SManga {
    SManga {
        url: manga.manga_id.clone(),
        title: Some(manga.title.clone()),
        thumbnail_url: manga.thumbnail(),
        ..SManga::default()
    }
}

fn to_status(status: i32) -> i32 {
    match status {
        1 => ONGOING_STATUS,
        2 => COMPLETED_STATUS,
        3 => ON_HIATUS_STATUS,
        _ => UNKNOWN_STATUS,
    }
}

fn apply_details(mut manga: SManga, details: &ShinigamiMangaDetailDataDto) -> SManga {
    if let Some(title) = details
        .title
        .as_deref()
        .filter(|title| !title.trim().is_empty())
    {
        manga.title = Some(title.to_owned());
    }
    if let Some(thumbnail) = details.thumbnail() {
        manga.thumbnail_url = Some(thumbnail);
    }
    manga.author = Some(details.taxonomy_names("Author").unwrap_or_default());
    manga.artist = Some(details.taxonomy_names("Artist").unwrap_or_default());
    manga.status = to_status(details.status);
    let format = details.taxonomy_names("Format");
    let votes = details
        .rating_count
        .filter(|count| *count > 0)
        .and_then(|count| i32::try_from(count).ok());
    manga.rating = details
        .weighted_score
        .filter(|score| *score > 0.0)
        .map(|score| format!("{score:.1}").parse::<f64>().unwrap_or(score))
        .and_then(|score| rating_from_scale(score, 10.0, votes));
    let title_trimmed = manga.title.as_deref().unwrap_or("").trim();
    let mut alt_titles = Vec::new();
    if let Some(raw) = details.alt_title.as_deref() {
        for part in raw.split('|') {
            let trimmed = part.trim();
            if !trimmed.is_empty()
                && !trimmed.eq_ignore_ascii_case(title_trimmed)
                && !alt_titles
                    .iter()
                    .any(|existing: &String| existing == trimmed)
            {
                alt_titles.push(trimmed.to_owned());
            }
        }
    }
    manga.alt_titles = alt_titles;
    manga.description = description(details, format.as_deref());
    manga.stats = MangaStats {
        views: details.view_count,
        likes: None,
        followers: details.bookmark_count,
    };
    let mut genre_list: Vec<String> = Vec::new();
    if let Some(items) = details.taxonomy.get("Genre") {
        genre_list.extend(items.iter().map(|item| item.name.clone()));
    }
    if let Some(items) = details.taxonomy.get("Format") {
        genre_list.extend(items.iter().map(|item| item.name.clone()));
    }
    manga.genre = Some(genre_list.join(", "));
    manga.genres = genre_list;
    manga.original_language = details
        .taxonomy
        .get("Format")
        .filter(|items| items.len() == 1)
        .and_then(|items| items.first())
        .and_then(|item| comic_type_language(&item.name))
        .map(str::to_owned);
    manga.initialized = true;
    manga
}

fn description(details: &ShinigamiMangaDetailDataDto, format: Option<&str>) -> Option<String> {
    let mut builder = MarkdownDescription::new();
    builder.description(Some(&details.description));
    builder.info(&[format.map(str::to_owned)]);
    builder.build()
}

fn parse_instant(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map_or(0, |when| when.timestamp_millis())
}

fn to_chapter(item: &ShinigamiChapterListDataDto) -> SChapter {
    let name = format!("Chapter {} {}", item.name, item.title);
    SChapter {
        url: item.chapter_id.clone(),
        name: name.trim().to_owned(),
        chapter_number: chapter_number(item.name),
        number: Some(chapter_number_string(item.name)),
        scanlator: None,
        date_upload: parse_instant(&item.date),
        memo: Map::new(),
        ..Default::default()
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "SChapter.chapter_number is f32 (ADR-010)"
)]
fn chapter_number(value: f64) -> f32 {
    value as f32
}

fn pairs_filter(name: &str, values: &[(&str, &str)]) -> Filter {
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
        Filter::Sort {
            name: "Sort".to_owned(),
            values: SORT_VALUES
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            default: Some(SortSelection {
                index: 0,
                ascending: false,
            }),
        },
        pairs_filter("Format", &FORMAT_VALUES),
        pairs_filter("Type", &TYPE_VALUES),
        Filter::Select {
            name: "Status".to_owned(),
            values: STATUS_VALUES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Group {
            name: "Genre".to_owned(),
            filters: Vec::new(),
        },
        Filter::Group {
            name: "Theme".to_owned(),
            filters: Vec::new(),
        },
        pairs_filter("Sub-format", &SUBFORMAT_VALUES),
        Filter::Select {
            name: "Chapters".to_owned(),
            values: CHAPTER_VALUES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: FILTER_HINT.to_owned(),
        },
    ]
}

type Group<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a Vec<usize>);

#[derive(Default)]
struct SearchState {
    sort_index: i32,
    ascending: bool,
    checked: [Vec<usize>; 5],
    status: usize,
    chapters: usize,
}

impl SearchState {
    fn from_changes(changes: &[FilterChange]) -> Self {
        let mut state = Self::default();
        for change in changes {
            match change.position {
                0 => {
                    if let Some(sort) = change.sort_state {
                        state.sort_index = sort.index;
                        state.ascending = sort.ascending;
                    }
                }
                1 => collect_checks(&mut state.checked[0], change, FORMAT_VALUES.len()),
                2 => collect_checks(&mut state.checked[1], change, TYPE_VALUES.len()),
                3 => {
                    if let Some(index) = change.select_state.and_then(|v| usize::try_from(v).ok())
                        && index < STATUS_VALUES.len()
                    {
                        state.status = index;
                    }
                }
                6 => collect_checks(&mut state.checked[2], change, SUBFORMAT_VALUES.len()),
                7 => {
                    if let Some(index) = change.select_state.and_then(|v| usize::try_from(v).ok())
                        && index < CHAPTER_VALUES.len()
                    {
                        state.chapters = index;
                    }
                }
                _ => {}
            }
        }
        state
    }

    fn sort(&self) -> &'static str {
        match self.sort_index {
            1 => "new_manga",
            2 => "popularity",
            3 => "rating",
            4 => "title",
            _ => "latest",
        }
    }

    fn order(&self) -> &'static str {
        if self.sort_index == 4 || self.ascending {
            "asc"
        } else {
            "desc"
        }
    }

    fn query_string(&self, query: &str, page: i32) -> String {
        let mut url = format!(
            "{API_URL}/v1/manga/list?offset={}&limit={PAGE_SIZE}",
            (page - 1) * PAGE_SIZE
        );
        if !query.is_empty() {
            url.push_str("&q=");
            url.push_str(&query_encode(query));
        }
        url.push_str("&sort=");
        url.push_str(self.sort());
        url.push_str("&sort_order=");
        url.push_str(self.order());
        let groups: [Group<'_>; 3] = [
            ("format", &FORMAT_VALUES, &self.checked[0]),
            ("type", &TYPE_VALUES, &self.checked[1]),
            ("subformat", &SUBFORMAT_VALUES, &self.checked[2]),
        ];
        for (param, values, selected) in groups {
            let joined: Vec<&str> = selected
                .iter()
                .filter_map(|index| values.get(*index).map(|(_, value)| *value))
                .collect();
            if !joined.is_empty() {
                url.push('&');
                url.push_str(param);
                url.push('=');
                url.push_str(&joined.join(","));
            }
        }
        let status = STATUS_VALUES
            .get(self.status)
            .map_or("", |(_, value)| *value);
        if !status.is_empty() {
            url.push_str("&status=");
            url.push_str(status);
        }
        let chapters = CHAPTER_VALUES
            .get(self.chapters)
            .map_or("", |(_, value)| *value);
        if !chapters.is_empty() {
            url.push_str("&min_chapters=");
            url.push_str(chapters);
        }
        url
    }
}

fn collect_checks(slot: &mut Vec<usize>, change: &FilterChange, len: usize) {
    let Some(inner) = change.group_change.as_deref() else {
        return;
    };
    if let Ok(position) = usize::try_from(inner.position)
        && position < len
        && let Some(checked) = inner.check_box_state
    {
        if checked {
            if !slot.contains(&position) {
                slot.push(position);
            }
        } else {
            slot.retain(|index| *index != position);
        }
    }
}

#[async_trait]
impl Source for Shinigami {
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
        self.browse(format!(
            "{API_URL}/v1/manga/list?offset={}&limit={PAGE_SIZE}&sort=popularity",
            (page - 1) * PAGE_SIZE
        ))
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(format!(
            "{API_URL}/v1/manga/list?offset={}&limit={PAGE_SIZE}&sort=latest",
            (page - 1) * PAGE_SIZE
        ))
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let state = SearchState::from_changes(filters);
        self.browse(state.query_string(query, page)).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if manga.url.starts_with("/series/") {
            return Err(SourceError::Other(MIGRATE_ERROR.to_owned()));
        }
        let updated = if fetch_details {
            self.fetch_details(&manga).await?
        } else {
            manga.clone()
        };
        let chapters = if fetch_chapters {
            self.fetch_chapters(&manga).await?
        } else {
            chapters
        };
        let mut updated = updated;
        updated.initialized = true;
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
            manga.map(|manga| format!("{BASE_URL}/series/{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/chapter/{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if chapter.url.starts_with("/series/") {
            return Err(SourceError::Other(MIGRATE_ERROR.to_owned()));
        }
        let result: ShinigamiPageListDto = self
            .api_json(format!("{API_URL}/v1/chapter/detail/{}", chapter.url))
            .await?;
        let pages = &result.page_list;
        Ok(pages
            .chapter_page
            .pages
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!(
                    "{}{}{image}",
                    pages.base_url, pages.chapter_page.path
                )),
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
        let request = Request::get(url).header("DNT", "1").header("Sec-GPC", "1");
        let fetched = self.net.send(request).await?.success()?.into_fetched();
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
    fn sort_state_maps_to_api_parameters() {
        let state = SearchState {
            sort_index: 4,
            ..SearchState::default()
        };
        assert_eq!(state.sort(), "title");
        assert_eq!(state.order(), "asc");
        let state = SearchState {
            sort_index: 2,
            ..SearchState::default()
        };
        assert_eq!(state.sort(), "popularity");
        assert_eq!(state.order(), "desc");
    }

    #[test]
    fn search_query_keeps_kotlin_parameter_order() {
        let state = SearchState::default();
        assert_eq!(
            state.query_string("love", 2),
            "https://api.shinigami.io/v1/manga/list?offset=30&limit=30&q=love&sort=latest&sort_order=desc"
        );
    }

    #[test]
    fn checked_groups_join_with_commas() {
        let state = SearchState {
            checked: [vec![0, 2], Vec::new(), Vec::new(), Vec::new(), Vec::new()],
            ..SearchState::default()
        };
        let url = state.query_string("", 1);
        assert!(url.contains("&format=manga,manhua"));
    }

    #[test]
    fn chapter_names_trim_the_empty_title() {
        let item = ShinigamiChapterListDataDto {
            date: "2026-12-05T23:48:18Z".to_owned(),
            title: String::new(),
            name: 945.0,
            chapter_id: "eef0b342".to_owned(),
        };
        let chapter = to_chapter(&item);
        assert_eq!(chapter.name, "Chapter 945");
        assert_eq!(chapter.date_upload, 1_796_514_498_000);
    }

    #[test]
    fn empty_names_do_not_get_a_title_suffix() {
        let mut builder = MarkdownDescription::new();
        builder.info(&[None]);
        assert_eq!(builder.build(), None);
    }
}
