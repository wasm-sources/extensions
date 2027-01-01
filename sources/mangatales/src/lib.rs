mod crypto;
mod dto;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, TriState,
};
use ext_common::{Net, Request};
use serde::Serialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;

use crate::dto::{
    BrowseManga, ChapterRelease, EncryptedResponse, FilterDto, LatestChaptersDto, Manga, MangaDto,
    ReleaseDto, SearchMangaDto,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.mangatales.com";
const CDN_URL: &str = "https://media.mangatales.com";
const SOURCE_ID: i64 = 5_218_550_345_649_535_189;
const FILTER_HINT: &str = "اضغط على 'إعادة تعيين' لتحميل الفلاتر";
const NO_SUMMARY: &str = "لم يتم اضافة قصة بعد";
const MIN_CHAPTERS_ERROR: &str = "الحد الأدنى لعدد الفصول غير صالح";
const MAX_CHAPTERS_ERROR: &str = "الحد الأقصى لعدد الفصول غير صالح";
const START_DATE_ERROR: &str = "تاريخ بداية غير صالح";
const END_DATE_ERROR: &str = "تاريخ نهاية غير صالح";

const UNKNOWN_STATUS: i32 = 0;
const ONGOING_STATUS: i32 = 1;
const COMPLETED_STATUS: i32 = 2;

pub struct MangaTales {
    info: SourceInfo,
    net: Net,
}

#[derive(Serialize)]
struct SearchPayload<'a> {
    oneshot: OneShot,
    title: &'a str,
    page: i32,
    manga_types: IncludeExclude,
    story_status: IncludeExclude,
    translation_status: IncludeExclude,
    categories: IncludeExclude,
    chapters: MinMax,
    dates: StartEnd,
}

#[derive(Serialize)]
struct OneShot {
    value: bool,
}

#[derive(Serialize)]
struct IncludeExclude {
    include: Vec<Option<String>>,
    exclude: Vec<Option<String>>,
}

#[derive(Serialize)]
struct MinMax {
    min: String,
    max: String,
}

#[derive(Serialize)]
struct StartEnd {
    start: String,
    end: String,
}

struct Tag {
    id: &'static str,
    name: &'static str,
    state: TriState,
}

const TYPES: [Tag; 2] = [
    Tag {
        id: "1",
        name: "عربية",
        state: TriState::Include,
    },
    Tag {
        id: "2",
        name: "إنجليزي",
        state: TriState::Include,
    },
];

const ONESHOT: [Tag; 1] = [Tag {
    id: "oneshot",
    name: "نعم",
    state: TriState::Exclude,
}];

const STORY_STATUS: [Tag; 2] = [
    Tag {
        id: "2",
        name: "مستمرة",
        state: TriState::Ignore,
    },
    Tag {
        id: "3",
        name: "منتهية",
        state: TriState::Ignore,
    },
];

const TRANSLATION_STATUS: [Tag; 4] = [
    Tag {
        id: "0",
        name: "منتهية",
        state: TriState::Ignore,
    },
    Tag {
        id: "1",
        name: "مستمرة",
        state: TriState::Ignore,
    },
    Tag {
        id: "2",
        name: "متوقفة",
        state: TriState::Ignore,
    },
    Tag {
        id: "3",
        name: "غير مترجمة",
        state: TriState::Exclude,
    },
];

struct FilterState {
    types: Vec<TriState>,
    oneshot: TriState,
    story: Vec<TriState>,
    translation: Vec<TriState>,
    chapters: [String; 2],
    dates: [String; 2],
    categories: Vec<(String, TriState)>,
}

impl FilterState {
    fn defaults(category_ids: &[String]) -> Self {
        Self {
            types: TYPES.iter().map(|tag| tag.state).collect(),
            oneshot: ONESHOT[0].state,
            story: STORY_STATUS.iter().map(|tag| tag.state).collect(),
            translation: TRANSLATION_STATUS.iter().map(|tag| tag.state).collect(),
            chapters: [String::new(), String::new()],
            dates: [String::new(), String::new()],
            categories: category_ids
                .iter()
                .map(|id| (id.clone(), TriState::Ignore))
                .collect(),
        }
    }

    fn apply(&mut self, changes: &[FilterChange]) {
        for change in changes {
            let Some(inner) = change.group_change.as_deref() else {
                continue;
            };
            let Ok(position) = usize::try_from(inner.position) else {
                continue;
            };
            match change.position {
                0 => set_tri(&mut self.types, position, inner.tri_state),
                1 => {
                    if let Some(state) = inner.tri_state {
                        self.oneshot = state;
                    }
                }
                2 => set_tri(&mut self.story, position, inner.tri_state),
                3 => set_tri(&mut self.translation, position, inner.tri_state),
                4 => {
                    if let (Some(text), Some(slot)) =
                        (&inner.text_state, self.chapters.get_mut(position))
                    {
                        slot.clone_from(text);
                    }
                }
                5 => {
                    if let (Some(text), Some(slot)) =
                        (&inner.text_state, self.dates.get_mut(position))
                    {
                        slot.clone_from(text);
                    }
                }
                6 => {
                    if let (Some(state), Some((_, slot))) =
                        (inner.tri_state, self.categories.get_mut(position))
                    {
                        *slot = state;
                    }
                }
                _ => {}
            }
        }
    }

    fn included(ids: &[&'static str], states: &[TriState]) -> Vec<Option<String>> {
        ids.iter()
            .zip(states)
            .filter(|(_, state)| **state == TriState::Include)
            .map(|(id, _)| Some((*id).to_owned()))
            .collect()
    }

    fn excluded(ids: &[&'static str], states: &[TriState]) -> Vec<Option<String>> {
        ids.iter()
            .zip(states)
            .filter(|(_, state)| **state == TriState::Exclude)
            .map(|(id, _)| Some((*id).to_owned()))
            .collect()
    }

    fn payload<'a>(&self, query: &'a str, page: i32) -> Result<SearchPayload<'a>, SourceError> {
        let type_ids: Vec<&'static str> = TYPES.iter().map(|tag| tag.id).collect();
        let story_ids: Vec<&'static str> = STORY_STATUS.iter().map(|tag| tag.id).collect();
        let translation_ids: Vec<&'static str> =
            TRANSLATION_STATUS.iter().map(|tag| tag.id).collect();

        let mut category_include = vec![None];
        let mut category_exclude = Vec::new();
        for (index, (id, state)) in self.categories.iter().enumerate() {
            let _ = index;
            match state {
                TriState::Include => category_include.push(Some(id.clone())),
                TriState::Exclude => category_exclude.push(Some(id.clone())),
                TriState::Ignore => {}
            }
        }

        Ok(SearchPayload {
            oneshot: OneShot {
                value: self.oneshot == TriState::Include,
            },
            title: query,
            page,
            manga_types: IncludeExclude {
                include: Self::included(&type_ids, &self.types),
                exclude: Self::excluded(&type_ids, &self.types),
            },
            story_status: IncludeExclude {
                include: Self::included(&story_ids, &self.story),
                exclude: Self::excluded(&story_ids, &self.story),
            },
            translation_status: IncludeExclude {
                include: Self::included(&translation_ids, &self.translation),
                exclude: Self::excluded(&translation_ids, &self.translation),
            },
            categories: IncludeExclude {
                include: category_include,
                exclude: category_exclude,
            },
            chapters: MinMax {
                min: number_text(&self.chapters[0], MIN_CHAPTERS_ERROR)?,
                max: number_text(&self.chapters[1], MAX_CHAPTERS_ERROR)?,
            },
            dates: StartEnd {
                start: date_text(&self.dates[0], START_DATE_ERROR)?,
                end: date_text(&self.dates[1], END_DATE_ERROR)?,
            },
        })
    }
}

fn set_tri(states: &mut [TriState], position: usize, state: Option<TriState>) {
    if let (Some(slot), Some(state)) = (states.get_mut(position), state) {
        *slot = state;
    }
}

fn number_text(raw: &str, error: &str) -> Result<String, SourceError> {
    if raw.is_empty() {
        return Ok(String::new());
    }
    raw.parse::<i64>()
        .map(|_| raw.to_owned())
        .map_err(|_error| SourceError::Other(error.to_owned()))
}

fn date_text(raw: &str, error: &str) -> Result<String, SourceError> {
    if raw.is_empty() {
        return Ok(String::new());
    }
    NaiveDate::parse_from_str(raw, "%Y/%m/%d")
        .map(|_| raw.to_owned())
        .map_err(|_error| SourceError::Other(error.to_owned()))
}

fn tag_filter(tag: &Tag) -> Filter {
    Filter::TriState {
        name: tag.name.to_owned(),
        default: tag.state,
    }
}

fn group(name: &str, filters: Vec<Filter>) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters,
    }
}

fn text_filter(name: &str) -> Filter {
    Filter::Text {
        name: name.to_owned(),
        default: String::new(),
    }
}

fn build_filters(categories: &[(String, String)]) -> Vec<Filter> {
    let mut filters = vec![
        group("الأصل", TYPES.iter().map(tag_filter).collect()),
        group("ونشوت؟", ONESHOT.iter().map(tag_filter).collect()),
        group("حالة القصة", STORY_STATUS.iter().map(tag_filter).collect()),
        group(
            "حالة الترجمة",
            TRANSLATION_STATUS.iter().map(tag_filter).collect(),
        ),
        group(
            "عدد الفصول",
            vec![text_filter("على الأقل"), text_filter("على الأكثر")],
        ),
        group(
            "تاريخ النشر",
            vec![
                text_filter("(yyyy/MM/dd) تاريخ النشر)"),
                text_filter("(yyyy/MM/dd) تاريخ الإنتهاء)"),
            ],
        ),
    ];
    if !categories.is_empty() {
        filters.push(group(
            "التصنيفات",
            categories
                .iter()
                .map(|(_, name)| Filter::TriState {
                    name: name.clone(),
                    default: TriState::Ignore,
                })
                .collect(),
        ));
    }
    filters.push(Filter::Separator {
        name: String::new(),
    });
    filters.push(Filter::Header {
        name: FILTER_HINT.to_owned(),
    });
    filters
}

fn create_thumbnail(manga_id: i64, cover: &str) -> String {
    format!("{CDN_URL}/uploads/manga/cover/{manga_id}/large_{cover}")
}

fn to_smanga(manga: &BrowseManga) -> SManga {
    SManga {
        url: format!("/mangas/{}", manga.id),
        title: Some(manga.title.clone()),
        thumbnail_url: manga
            .cover
            .as_deref()
            .map(|cover| create_thumbnail(manga.id, cover)),
        ..SManga::default()
    }
}

fn joined_names(names: &[crate::dto::NameDto]) -> String {
    names
        .iter()
        .map(|name| name.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn translation_text(status: i32) -> &'static str {
    match status {
        0 => "منتهية",
        1 => "مستمرة",
        2 => "متوقفة",
        _ => "مجهول",
    }
}

fn manga_description(manga: &Manga) -> String {
    let summary = manga
        .summary
        .as_deref()
        .filter(|text| !text.is_empty())
        .unwrap_or(NO_SUMMARY);
    let mut description = summary.to_owned();
    description.push_str("\n\nحالة الترجمة:\n• ");
    description.push_str(translation_text(manga.tl_status));
    let titles: Vec<&str> = [
        manga.synonyms.as_deref(),
        manga.ar_title.as_deref(),
        manga.japanese.as_deref(),
        manga.english.as_deref(),
    ]
    .into_iter()
    .flatten()
    .filter(|title| !title.is_empty())
    .collect();
    if !titles.is_empty() {
        description.push_str("\n\nمسميّات أخرى:\n• ");
        description.push_str(&titles.join("\n• "));
    }
    description
}

fn manga_genre(manga: &Manga) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if let Some(title) = manga.kind.title.as_deref() {
        parts.push(title);
    }
    parts.push(&manga.kind.name);
    for category in &manga.categories {
        parts.push(&category.name);
    }
    parts.join(", ")
}

fn details_to_smanga(manga: &Manga) -> SManga {
    SManga {
        title: Some(manga.title.clone()),
        thumbnail_url: manga
            .cover
            .as_deref()
            .map(|cover| create_thumbnail(manga.id, cover)),
        artist: Some(joined_names(&manga.artists)),
        author: Some(joined_names(&manga.authors)),
        status: match manga.status {
            2 => ONGOING_STATUS,
            3 => COMPLETED_STATUS,
            _ => UNKNOWN_STATUS,
        },
        genre: Some(manga_genre(manga)),
        description: Some(manga_description(manga)),
        initialized: true,
        ..SManga::default()
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "SChapter.chapter_number is f32 (ADR-010)"
)]
fn chapter_number(raw: &serde_json::Value) -> f32 {
    raw.as_f64().map_or(-1.0, |value| value as f32)
}

fn chapter_number_text(number: f32) -> String {
    if number.fract() > 0.0 {
        number.to_string()
    } else {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "whole chapter numbers are small integers"
        )]
        let whole = number as i64;
        whole.to_string()
    }
}

fn parse_instant(raw: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|when| when.timestamp_millis())
}

fn release_to_chapter(release: &ChapterRelease) -> SChapter {
    let number = chapter_number(&release.chapter);
    let suffix = if release.title.trim().is_empty() {
        String::new()
    } else {
        format!(" - {}", release.title)
    };
    SChapter {
        url: format!("/r/{}", release.id),
        name: format!("{}{}", chapter_number_text(number), suffix),
        chapter_number: number,
        scanlator: Some(release.team_name.clone()),
        date_upload: parse_instant(&release.created_at).unwrap_or(0),
        memo: Map::new(),
        ..Default::default()
    }
}

fn sort_chapters(mut chapters: Vec<SChapter>) -> Vec<SChapter> {
    chapters.sort_by(|left, right| {
        right
            .chapter_number
            .total_cmp(&left.chapter_number)
            .then(right.date_upload.cmp(&left.date_upload))
    });
    chapters
}

impl MangaTales {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Manga Tales".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: "Manga Tales (AR)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_categories(&self) -> Result<Vec<(String, String)>, SourceError> {
        let filters: Vec<FilterDto> = self.get_json(format!("{BASE_URL}/api/categories")).await?;
        Ok(filters
            .into_iter()
            .map(|filter| (filter.id.to_string(), filter.name))
            .collect())
    }

    async fn search_page(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let categories: Vec<String> = if changes.iter().any(|change| change.position == 6) {
            self.fetch_categories()
                .await?
                .into_iter()
                .map(|(id, _)| id)
                .collect()
        } else {
            Vec::new()
        };
        let mut state = FilterState::defaults(&categories);
        state.apply(changes);
        let payload = state.payload(query, page)?;
        let body = serde_json::to_string(&payload)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let request = Request::post(format!("{BASE_URL}/api/mangas/search"), body.into_bytes())
            .header("Content-Type", "application/json");
        let response = self.net.send(request).await?.success()?;
        let envelope: EncryptedResponse = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let decrypted = crypto::decrypt(&envelope.data)?;
        let data: SearchMangaDto = serde_json::from_str(&decrypted)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mangas = data.mangas.iter().map(to_smanga).collect::<Vec<_>>();
        Ok(MangasPage {
            has_next_page: mangas.len() == 50,
            mangas,
        })
    }
}

#[async_trait]
impl Source for MangaTales {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters(&[]))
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
        let data: LatestChaptersDto = self
            .get_json(format!("{BASE_URL}/api/releases?page={page}"))
            .await?;
        let releases: Vec<&BrowseManga> = data
            .releases
            .iter()
            .map(|release| &release.manga)
            .filter(|manga| !manga.is_novel)
            .collect();
        let mut seen = std::collections::HashSet::new();
        let mangas = releases
            .iter()
            .map(|manga| to_smanga(manga))
            .filter(|manga| seen.insert(manga.url.clone()))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: releases.len() >= 30,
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
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let data: MangaDto = self
            .get_json(format!("{BASE_URL}/api{}", manga.url))
            .await?;
        let chapters = data.manga_releases.iter().map(release_to_chapter).collect();
        Ok(MangaUpdate {
            manga: details_to_smanga(&data.manga_data),
            chapters: sort_chapters(chapters),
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
        let id = chapter.url.rsplit('/').next().unwrap_or(&chapter.url);
        let release: ReleaseDto = self
            .get_json(format!("{BASE_URL}/api/releases/{id}"))
            .await?;
        Ok(release
            .pages()
            .into_iter()
            .enumerate()
            .map(|(index, path)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{CDN_URL}/uploads/releases/{path}")),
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
    fn chapter_names_match_the_kotlin_format() {
        let release = ChapterRelease {
            id: 3218,
            chapter: serde_json::json!(27),
            title: "extra".to_owned(),
            team_name: "team".to_owned(),
            created_at: "2026-08-13T12:40:53.996Z".to_owned(),
        };
        let chapter = release_to_chapter(&release);
        assert_eq!(chapter.name, "27 - extra");
        assert_eq!(chapter.url, "/r/3218");
        assert_eq!(chapter.chapter_number, 27.0);
        assert_eq!(chapter.date_upload, 1_786_624_853_996);
    }

    #[test]
    fn fractional_chapters_keep_their_decimals() {
        assert_eq!(chapter_number_text(25.5), "25.5");
        assert_eq!(chapter_number_text(26.0), "26");
        assert_eq!(chapter_number_text(10.1), "10.1");
    }

    #[test]
    fn payload_serializes_in_kotlin_field_order() {
        let state = FilterState::defaults(&[]);
        let payload = state.payload("love", 1).unwrap();
        let body = serde_json::to_string(&payload).unwrap();
        assert_eq!(
            body,
            "{\"oneshot\":{\"value\":false},\"title\":\"love\",\"page\":1,\"manga_types\":{\"include\":[\"1\",\"2\"],\"exclude\":[]},\"story_status\":{\"include\":[],\"exclude\":[]},\"translation_status\":{\"include\":[],\"exclude\":[\"3\"]},\"categories\":{\"include\":[null],\"exclude\":[]},\"chapters\":{\"min\":\"\",\"max\":\"\"},\"dates\":{\"start\":\"\",\"end\":\"\"}}"
        );
    }

    #[test]
    fn invalid_chapter_bounds_are_rejected() {
        let mut state = FilterState::defaults(&[]);
        state.chapters[0] = "abc".to_owned();
        assert_eq!(
            state.payload("", 1).err().map(|error| error.to_string()),
            Some(MIN_CHAPTERS_ERROR.to_owned())
        );
        state.chapters[0] = "3".to_owned();
        state.dates[1] = "2024-01-01".to_owned();
        assert_eq!(
            state.payload("", 1).err().map(|error| error.to_string()),
            Some(END_DATE_ERROR.to_owned())
        );
    }

    #[test]
    fn chapters_sort_by_number_then_date() {
        let mut chapters = vec![
            SChapter {
                chapter_number: 2.0,
                date_upload: 10,
                ..SChapter::default()
            },
            SChapter {
                chapter_number: 3.0,
                date_upload: 5,
                ..SChapter::default()
            },
            SChapter {
                chapter_number: 3.0,
                date_upload: 9,
                ..SChapter::default()
            },
        ];
        chapters = sort_chapters(chapters);
        let numbers: Vec<f32> = chapters
            .iter()
            .map(|chapter| chapter.chapter_number)
            .collect();
        assert_eq!(numbers, vec![3.0, 3.0, 2.0]);
        assert_eq!(chapters.first().unwrap().date_upload, 9);
    }
}
