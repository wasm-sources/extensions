#[cfg(target_arch = "wasm32")]
mod wasm;

mod nextjs;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request, Response};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;

use crate::nextjs::extract_nextjs_response;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://ortegascans.fr";
const SOURCE_ID: i64 = 8_598_370_605_081_191_622;
const PREF_HIDE_PREMIUM: &str = "pref_hide_premium";
const DETAILS_PATH: &str = "serie";

const SORT_VALUES: &[(&str, &str)] = &[
    ("Popularité", "popular"),
    ("Ordre alphabétique", "alpha"),
    ("Plus récent", "recent"),
];

const STATUS_VALUES: &[(&str, &str)] = &[
    ("En cours", "en cours"),
    ("Terminé", "terminé"),
    ("En pause", "en pause"),
    ("Annulé", "annulé"),
];

const TAG_VALUES: &[&str] = &[
    "Comédie",
    "Domination",
    "Drame",
    "Fantasy",
    "Hardcore",
    "Harem",
    "Historique",
    "Humiliation",
    "Isekai",
    "Magie",
    "Mature",
    "Milf",
    "NTR",
    "Pouvoir",
    "Revanche",
    "Romance",
    "Slice of Life",
    "Surnaturel",
    "Système",
    "Vie Scolaire",
];

const MIN_CHAPTERS_DEFAULT: &str = "0";
const MAX_CHAPTERS_DEFAULT: &str = "9999";

#[derive(Deserialize)]
struct SeriesResponse {
    data: Vec<SeriesDto>,
    #[serde(rename = "hasMore")]
    has_more: bool,
}

#[derive(Deserialize)]
struct SeriesDto {
    id: String,
    title: String,
    slug: String,
}

#[derive(Deserialize)]
struct MangaDetailsDataDto {
    manga: MangaDto,
}

#[derive(Deserialize)]
struct MangaDto {
    id: String,
    title: String,
    slug: String,
    description: Option<String>,
    status: Option<String>,
    author: Option<String>,
    artist: Option<String>,
    #[serde(rename = "alternativeNames")]
    alternative_names: Option<String>,
    #[serde(default)]
    categories: Vec<String>,
    #[serde(default)]
    chapters: Vec<ChapterDto>,
}

#[derive(Deserialize)]
struct ChapterDto {
    id: String,
    number: f64,
    title: Option<String>,
    #[serde(rename = "isPremium", default)]
    is_premium: bool,
    #[serde(rename = "createdAt")]
    created_at: String,
}

#[derive(Deserialize)]
struct PageListDto {
    images: Vec<ImageDto>,
}

#[derive(Deserialize)]
struct ImageDto {
    index: i32,
    url: String,
}

pub struct Ortegascans {
    info: SourceInfo,
    net: Net,
    hide_premium: Mutex<Option<bool>>,
}

impl Ortegascans {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Ortega Scans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Ortega Scans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            hide_premium: Mutex::new(None),
        }
    }

    fn stored(&self) -> Option<bool> {
        self.hide_premium.lock().ok().and_then(|guard| *guard)
    }

    fn hides_premium(&self) -> bool {
        self.stored().unwrap_or(false)
    }

    fn preferences_list(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(PREF_HIDE_PREMIUM.to_owned()),
            title: Some("Masquer les chapitres premium".to_owned()),
            summary: Some("Masquer les chapitres verrouillés du site".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.stored().unwrap_or(true)),
            default: true,
        }]
    }

    async fn get_response(&self, url: String) -> Result<Response, SourceError> {
        self.net.send(Request::get(url)).await?.success()
    }

    async fn get_search_mangas(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let min_chapters = text_value(filters, 3, MIN_CHAPTERS_DEFAULT)?;
        let max_chapters = text_value(filters, 4, MAX_CHAPTERS_DEFAULT)?;
        let mut url = format!("{BASE_URL}/api/series");
        url.push_str("?limit=18");
        url.push_str("&page=");
        url.push_str(&page.to_string());
        url.push_str("&search=");
        url.push_str(&query_component(query));
        url.push_str("&tags=");
        url.push_str(&query_component(&group_values(filters, 2, TAG_VALUES)));
        url.push_str("&status=");
        url.push_str(&query_component(&group_values(filters, 1, status_names())));
        url.push_str("&sort=");
        url.push_str(&select_value(filters, 0, SORT_VALUES));
        url.push_str("&minChapters=");
        url.push_str(&query_component(&min_chapters));
        url.push_str("&isOrtegaOnly=false");
        url.push_str("&unreadOnly=false");
        url.push_str("&maxChapters=");
        url.push_str(&query_component(&max_chapters));

        let response = self.get_response(url).await?;
        let dto: SeriesResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mangas = dto
            .data
            .into_iter()
            .map(|series| SManga {
                url: series.slug.clone(),
                title: Some(series.title),
                thumbnail_url: Some(format!("{BASE_URL}/api/covers/{}.webp", series.slug)),
                status: 0,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: memo([("id", series.id.as_str())]),
                ..SManga::default()
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: dto.has_more,
        })
    }

    async fn get_manga_update(&self, manga: &SManga) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}/{DETAILS_PATH}/{}", manga_slug(manga)?);
        let response = self.get_response(url).await?;
        let content_type = header(&response, "content-type");
        let found = extract_nextjs_response(&content_type, &response.text(), &|value| {
            value.get("manga").is_some()
        })
        .map_err(|error| SourceError::Other(error.to_string()))?;
        let Some(found) = found else {
            return Err(SourceError::Other(
                "Impossible d'extraire les détails du manga".to_owned(),
            ));
        };
        let dto: MangaDetailsDataDto =
            serde_json::from_value(found).map_err(|error| SourceError::Other(error.to_string()))?;
        let manga_dto = dto.manga;
        let hide_premium = self.hides_premium();
        let chapters = manga_dto
            .chapters
            .iter()
            .filter(|chapter| !hide_premium || !chapter.is_premium)
            .map(|chapter| chapter_to_schapter(chapter, &manga_dto.slug))
            .collect();
        Ok(MangaUpdate {
            manga: details_to_smanga(&manga_dto),
            chapters,
            related: None,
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

fn status_names() -> &'static [&'static str] {
    STATUS_VALUES
        .iter()
        .map(|(name, _)| *name)
        .collect::<Vec<_>>()
        .leak()
}

fn memo<const N: usize>(entries: [(&str, &str); N]) -> Map<String, Value> {
    entries
        .into_iter()
        .map(|(key, value)| (key.to_owned(), Value::String(value.to_owned())))
        .collect()
}

fn select_value(changes: &[FilterChange], position: i32, values: &[(&str, &str)]) -> String {
    let state = changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    values
        .get(state)
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

fn group_values(changes: &[FilterChange], position: i32, values: &[&str]) -> String {
    changes
        .iter()
        .filter(|change| change.position == position)
        .filter_map(|change| change.group_change.as_deref())
        .filter(|inner| inner.check_box_state == Some(true))
        .filter_map(|inner| usize::try_from(inner.position).ok())
        .filter_map(|index| values.get(index).copied())
        .collect::<Vec<_>>()
        .join(",")
}

fn text_value(
    changes: &[FilterChange],
    position: i32,
    default: &str,
) -> Result<String, SourceError> {
    let state = changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.text_state.clone())
        .unwrap_or_default();
    let value = if state.is_empty() {
        default.to_owned()
    } else {
        state
    };
    if value.parse::<i32>().is_err() {
        return Err(SourceError::Other(format!(
            "Le champ '{}' doit être un nombre entier",
            text_name(position)
        )));
    }
    Ok(value)
}

const fn text_name(position: i32) -> &'static str {
    if position == 3 {
        "Nombre minimum de chapitres"
    } else {
        "Nombre maximum de chapitres"
    }
}

fn manga_slug(manga: &SManga) -> Result<String, SourceError> {
    if !manga.url.starts_with('{') {
        return Ok(manga.url.clone());
    }
    let value: Value =
        serde_json::from_str(&manga.url).map_err(|error| SourceError::Other(error.to_string()))?;
    value
        .get("slug")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other("slug manquant".to_owned()))
}

fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
    if chapter.url.starts_with('{') {
        return Err(SourceError::Other(
            "Ancien format de chapitre détecté. Actualisez la liste des chapitres.".to_owned(),
        ));
    }
    let memo_slug = chapter
        .memo
        .get("mangaSlug")
        .and_then(Value::as_str)
        .ok_or_else(|| SourceError::Other("mangaSlug manquant".to_owned()))?;
    let number = chapter
        .memo
        .get("number")
        .and_then(Value::as_str)
        .ok_or_else(|| SourceError::Other("number manquant".to_owned()))?;
    Ok(format!(
        "{BASE_URL}/{DETAILS_PATH}/{memo_slug}/chapter/{number}"
    ))
}

fn chapter_to_schapter(chapter: &ChapterDto, manga_slug: &str) -> SChapter {
    let chapter_number = chapter.number.to_string().replace(".0", "");
    let mut name = String::new();
    if chapter.is_premium {
        name.push_str("🔒 ");
    }
    name.push_str("Chapitre ");
    name.push_str(&chapter_number);
    if let Some(title) = chapter.title.as_deref() {
        name.push_str(" - ");
        name.push_str(title);
    }
    let created_at = chapter
        .created_at
        .strip_prefix("$D")
        .unwrap_or(&chapter.created_at);
    SChapter {
        url: chapter.id.clone(),
        name,
        number: Some(ext_common::metadata::chapter_number_string(chapter.number)),
        chapter_number: chapter.number.to_string().parse().unwrap_or(-1.0),
        content_access: if chapter.is_premium {
            ext_common::api::ContentAccess::Locked
        } else {
            ext_common::api::ContentAccess::Open
        },
        scanlator: None,
        date_upload: DateTime::parse_from_rfc3339(created_at)
            .map_or(0, |date| date.timestamp_millis()),
        memo: memo([
            ("mangaSlug", manga_slug),
            ("number", chapter_number.as_str()),
        ]),
        ..Default::default()
    }
}

fn details_to_smanga(manga: &MangaDto) -> SManga {
    let description = [
        manga.description.clone(),
        manga
            .alternative_names
            .as_ref()
            .map(|names| format!("Noms alternatifs : {names}")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join("\n\n");
    SManga {
        url: manga.slug.clone(),
        title: Some(manga.title.clone()),
        thumbnail_url: Some(format!("{BASE_URL}/api/covers/{}.webp", manga.slug)),
        description: Some(description),
        author: manga.author.clone(),
        artist: manga.artist.clone(),
        status: status_code(manga.status.as_deref()),
        genres: manga.categories.clone(),
        alt_titles: manga.alternative_names.iter().cloned().collect(),
        genre: Some(manga.categories.join(", ")),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: memo([("id", manga.id.as_str())]),
        ..Default::default()
    }
}

fn status_code(status: Option<&str>) -> i32 {
    match status.map(str::to_lowercase).as_deref() {
        Some("en cours" | "ongoing") => 1,
        Some("terminé" | "complete") => 2,
        Some("en pause" | "on hold") => 6,
        Some("annulé" | "canceled") => 5,
        _ => 0,
    }
}

fn header(response: &Response, name: &str) -> String {
    response
        .headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map_or_else(String::new, |(_, value)| value.clone())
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

fn push_encoded(out: &mut String, byte: u8) {
    out.push('%');
    let _formatted = std::fmt::Write::write_fmt(out, format_args!("{byte:02X}"));
}

#[async_trait]
impl Source for Ortegascans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Trier par".to_owned(),
                values: SORT_VALUES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Group {
                name: "Statut".to_owned(),
                filters: STATUS_VALUES
                    .iter()
                    .map(|(label, _)| Filter::CheckBox {
                        name: (*label).to_owned(),
                        default: false,
                    })
                    .collect(),
            },
            Filter::Group {
                name: "Tags".to_owned(),
                filters: TAG_VALUES
                    .iter()
                    .map(|name| Filter::CheckBox {
                        name: (*name).to_owned(),
                        default: false,
                    })
                    .collect(),
            },
            Filter::Text {
                name: "Nombre minimum de chapitres".to_owned(),
                default: MIN_CHAPTERS_DEFAULT.to_owned(),
            },
            Filter::Text {
                name: "Nombre maximum de chapitres".to_owned(),
                default: MAX_CHAPTERS_DEFAULT.to_owned(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences_list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(value) = value
            && let Ok(mut guard) = self.hide_premium.lock()
        {
            *guard = Some(value);
        }
        Ok(self.preferences_list())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let changes = [FilterChange {
            position: 0,
            select_state: Some(0),
            ..FilterChange::default()
        }];
        self.get_search_mangas(page, "", &changes).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let changes = [FilterChange {
            position: 0,
            select_state: Some(2),
            ..FilterChange::default()
        }];
        self.get_search_mangas(page, "", &changes).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.get_search_mangas(page, query, filters).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.get_manga_update(&manga).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga
            .map(|manga| manga_slug(manga).map(|slug| format!("{BASE_URL}/{DETAILS_PATH}/{slug}")))
            .transpose()?;
        let chapter_urls = chapters
            .iter()
            .map(|chapter| chapter_url(chapter).map(Some))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = chapter_url(chapter)?;
        let response = self.get_response(url).await?;
        let content_type = header(&response, "content-type");
        let found = extract_nextjs_response(&content_type, &response.text(), &|value| {
            value.get("images").is_some()
        })
        .map_err(|error| SourceError::Other(error.to_string()))?;
        let Some(found) = found else {
            return Err(SourceError::Other(
                "Impossible d'extraire la liste des pages".to_owned(),
            ));
        };
        let dto: PageListDto =
            serde_json::from_value(found).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(dto
            .images
            .into_iter()
            .map(|image| Page {
                index: image.index,
                url: String::new(),
                image_url: Some(if image.url.starts_with("http") {
                    image.url
                } else {
                    format!("{BASE_URL}{}", image.url)
                }),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_status_names() {
        assert_eq!(status_code(Some("en cours")), 1);
        assert_eq!(status_code(Some("Terminé")), 2);
        assert_eq!(status_code(Some("En pause")), 6);
        assert_eq!(status_code(Some("Annulé")), 5);
        assert_eq!(status_code(Some("inconnu")), 0);
        assert_eq!(status_code(None), 0);
    }

    #[test]
    fn strips_the_trailing_zero_of_integral_numbers() {
        assert_eq!(95.0_f64.to_string().replace(".0", ""), "95");
        assert_eq!(95.5_f64.to_string().replace(".0", ""), "95.5");
    }

    #[test]
    fn parses_legacy_manga_urls() {
        let manga = SManga {
            url: r#"{"slug":"some-slug"}"#.to_owned(),
            ..SManga::default()
        };
        assert_eq!(manga_slug(&manga).unwrap(), "some-slug");
        let plain = SManga {
            url: "plain-slug".to_owned(),
            ..SManga::default()
        };
        assert_eq!(manga_slug(&plain).unwrap(), "plain-slug");
    }

    #[test]
    fn rejects_legacy_chapter_urls() {
        let chapter = SChapter {
            url: r#"{"number":1}"#.to_owned(),
            ..SChapter::default()
        };
        assert!(chapter_url(&chapter).is_err());
    }

    #[test]
    fn validates_integer_text_filters() {
        let text_change = |position: i32, value: &str| FilterChange {
            position,
            text_state: Some(value.to_owned()),
            ..FilterChange::default()
        };
        assert_eq!(text_value(&[], 3, "0").unwrap(), "0");
        assert_eq!(text_value(&[text_change(3, "5")], 3, "0").unwrap(), "5");
        assert!(text_value(&[text_change(3, "abc")], 3, "0").is_err());
    }

    #[test]
    fn encodes_query_components_like_okhttp() {
        assert_eq!(query_component("love"), "love");
        assert_eq!(query_component("Vie Scolaire"), "Vie+Scolaire");
        assert_eq!(query_component("a&b=c"), "a%26b%3Dc");
        assert_eq!(query_component("Terminé"), "Termin%C3%A9");
    }
}
