use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::NaiveDateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ReadingMode, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;

#[cfg(target_arch = "wasm32")]
mod wasm;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const API_HOST: &str = "https://manta.net";
const PREF_SHOW_LOCKED: &str = "show_locked_chapters";
const BLACK_IMAGE_MARKER: &str = "just-black.jpg";
const CATEGORY_POSITION: i32 = 2;

const SOURCES: &[(&str, i64)] = &[
    ("en", 8_753_096_034_341_798_862),
    ("es", 2_857_546_552_946_901_153),
];

const SPANISH_CATEGORIES: &[(&str, &str)] = &[
    ("Nueva", "tagId=288"),
    ("Exclusiva", "tagId=289"),
    ("Finalizada", "tagId=287"),
    ("Romantasía", "tagId=355"),
    ("Romance", "tagId=3"),
    ("BL", "tagId=16"),
    ("Comedia", "tagId=13"),
    ("Histórico", "tagId=7"),
    ("Vida cotidiana", "tagId=11"),
];

const ENGLISH_CATEGORIES: &[(&str, &str)] = &[
    ("Unlimited", "tagId=359"),
    ("New", "tagId=288"),
    ("Exclusive", "tagId=289"),
    ("Completed", "tagId=287"),
    ("Event", "tagId=354"),
    ("Romantasy", "tagId=355"),
    ("Romance", "tagId=3"),
    ("Fantasy/Sci-Fi", "tagId=14"),
    ("Drama", "tagId=2"),
    ("Thriller", "tagId=231"),
    ("BL", "tagId=16"),
    ("GL", "tagId=17"),
    ("Nonfiction", "tagId=249"),
    ("Action & Adventure", "tagId=361"),
    ("Comedy", "tagId=13"),
    ("Historical", "tagId=7"),
    ("Horror", "tagId=1"),
    ("School life", "tagId=74"),
    ("Slice of life", "tagId=11"),
    ("Sports", "tagId=6"),
    ("Suspense & Thriller", "tagId=362"),
];

#[derive(Deserialize)]
struct Response<T> {
    data: T,
}

#[derive(Deserialize)]
struct Series<T> {
    data: T,
    id: i64,
    image: Cover,
    #[serde(default)]
    episodes: Option<Vec<Episode>>,
}

#[derive(Deserialize)]
struct Title {
    title: Name,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Details {
    #[serde(default)]
    title: Option<Name>,
    tags: Vec<Tag>,
    #[serde(default)]
    is_completed: Option<bool>,
    description: Description,
    creators: Vec<Creator>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Episode {
    id: i64,
    ord: i64,
    #[serde(default)]
    data: Option<EpisodeData>,
    #[serde(default)]
    lock_data: Option<LockData>,
    #[serde(default)]
    open_at: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    cut_images: Option<Vec<Image>>,
}

impl Episode {
    fn timestamp(&self) -> i64 {
        let opened = timestamp(self.open_at.as_deref());
        if opened == 0 {
            timestamp(self.created_at.as_deref())
        } else {
            opened
        }
    }

    fn name(&self, lang: &str) -> String {
        let mut name = self
            .data
            .as_ref()
            .and_then(|data| data.title.clone())
            .unwrap_or_else(|| {
                let prefix = if lang == "es" { "Episodio" } else { "Episode" };
                format!("{prefix} {}", self.ord)
            });
        if self.lock_data.as_ref().is_some_and(LockData::is_locked) {
            name.push_str(" 🔒");
        }
        name
    }

    fn chapter(&self, lang: &str) -> SChapter {
        SChapter {
            url: self.id.to_string(),
            name: self.name(lang),
            number: Some(self.ord.to_string()),
            chapter_number: to_chapter_number(self.ord),
            date_upload: self.timestamp(),
            ..SChapter::default()
        }
    }
}

#[derive(Deserialize)]
struct EpisodeData {
    #[serde(default)]
    title: Option<String>,
}

#[derive(Deserialize)]
struct LockData {
    #[serde(default)]
    state: Option<i64>,
}

impl LockData {
    fn is_locked(&self) -> bool {
        self.state.is_some_and(|state| state != 110 && state != 130)
    }
}

#[derive(Deserialize)]
struct Creator {
    name: String,
    role: String,
}

#[derive(Deserialize)]
struct Description {
    long: String,
    #[serde(default)]
    short: Option<String>,
}

impl Description {
    fn as_string(&self) -> String {
        match &self.short {
            Some(short) => format!("{short}\n\n{}", self.long),
            None => self.long.clone(),
        }
    }
}

#[derive(Deserialize)]
struct Cover {
    #[serde(rename = "1280x1840_480", default)]
    size_480: Option<Image>,
    #[serde(rename = "1280x1840_720", default)]
    size_720: Option<Image>,
    #[serde(rename = "1440x3072", default)]
    size_full: Option<Image>,
    #[serde(rename = "1440x1440_480", default)]
    square_480: Option<Image>,
}

impl Cover {
    fn url(&self) -> String {
        self.size_480
            .as_ref()
            .or(self.size_720.as_ref())
            .or(self.size_full.as_ref())
            .or(self.square_480.as_ref())
            .map_or_else(String::new, |image| image.download_url.clone())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Image {
    download_url: String,
}

#[derive(Deserialize)]
struct Tag {
    name: Name,
}

#[derive(Deserialize)]
struct Name {
    #[serde(default)]
    en: Option<String>,
    #[serde(default)]
    es: Option<String>,
}

impl Name {
    fn as_string(&self, lang: &str) -> String {
        if lang == "es" {
            self.es
                .clone()
                .or_else(|| self.en.clone())
                .unwrap_or_default()
        } else {
            self.en
                .clone()
                .or_else(|| self.es.clone())
                .unwrap_or_default()
        }
    }
}

pub struct Manta {
    info: SourceInfo,
    net: Net,
    show_locked: Mutex<bool>,
}

impl Manta {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let base_url = format!("{API_HOST}/{lang}");
        Self {
            info: SourceInfo {
                id: source_id(lang),
                name: "Manta".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("Manta ({})", lang.to_uppercase()),
                base_url: Some(base_url.clone()),
                home_url: Some(base_url),
            },
            net,
            show_locked: Mutex::new(true),
        }
    }

    fn base_url(&self) -> &str {
        self.info.base_url.as_deref().unwrap_or(API_HOST)
    }

    fn lang(&self) -> &str {
        self.info.lang.as_str()
    }

    fn show_locked(&self) -> bool {
        self.show_locked.lock().is_ok_and(|guard| *guard)
    }

    fn categories(&self) -> &'static [(&'static str, &'static str)] {
        if self.lang() == "es" {
            SPANISH_CATEGORIES
        } else {
            ENGLISH_CATEGORIES
        }
    }

    fn request(&self, url: String) -> Request {
        Request::get(url)
            .header("Origin", API_HOST)
            .header("Accept-Language", self.lang())
    }

    async fn fetch_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self.net.send(self.request(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    fn search_url(&self, query: &str, changes: &[FilterChange]) -> String {
        let mut url = format!("{API_HOST}/manta/v1/search/series?lang={}", self.lang());
        if query.is_empty() {
            let state = changes
                .iter()
                .rev()
                .find(|change| change.position == CATEGORY_POSITION)
                .and_then(|change| change.select_state)
                .and_then(|state| usize::try_from(state).ok())
                .unwrap_or(0);
            let selected = self
                .categories()
                .get(state)
                .map_or("tagId=288", |(_, value)| *value);
            let (key, value) = selected.split_once('=').unwrap_or((selected, ""));
            url.push('&');
            url.push_str(key);
            url.push('=');
            url.push_str(value);
        } else {
            url.push_str("&q=");
            url.push_str(&encode_component(query));
        }
        url
    }

    fn preview_end_url(&self) -> String {
        let (heading, sub) = if self.lang() == "es" {
            (
                "Fin de la vista previa del capítulo",
                "Compra e inicia sesión con WebView y borra la caché del capítulo para leer completo",
            )
        } else {
            (
                "End of chapter preview",
                "Purchase and login via webview and clear chapter cache to read full",
            )
        };
        format!(
            "http://tachiyomi-lib-textinterceptor/{}/{}",
            encode_component(heading),
            encode_component(sub)
        )
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(self.request(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }
}

fn source_id(lang: &str) -> i64 {
    SOURCES
        .iter()
        .find(|(code, _)| *code == lang)
        .map_or(0, |(_, id)| *id)
}

fn filter_list(lang: &str) -> Vec<Filter> {
    let categories = if lang == "es" {
        SPANISH_CATEGORIES
    } else {
        ENGLISH_CATEGORIES
    };
    vec![
        Filter::Header {
            name: if lang == "es" {
                "Los filtros se ignoran al buscar"
            } else {
                "Filters are ignored when searching"
            }
            .to_owned(),
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Select {
            name: if lang == "es" {
                "Categoría".to_owned()
            } else {
                "Category".to_owned()
            },
            values: categories
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
    ]
}

fn preference_list(lang: &str, show_locked: bool) -> Vec<Preference> {
    let (title, summary) = if lang == "es" {
        (
            "Mostrar capítulos de pago/bloqueados",
            "Muestra los capítulos de pago o bloqueados en la lista de capítulos",
        )
    } else {
        (
            "Show paid/locked chapters",
            "Show paid or locked chapters in the chapter list",
        )
    };
    vec![Preference::SwitchPreference {
        key: Some(PREF_SHOW_LOCKED.to_owned()),
        title: Some(title.to_owned()),
        summary: Some(summary.to_owned()),
        visible: true,
        enabled: true,
        current_value: Some(show_locked),
        default: true,
    }]
}

fn to_manga(series: &Series<Title>, lang: &str) -> SManga {
    SManga {
        url: series.id.to_string(),
        title: Some(series.data.title.as_string(lang)),
        thumbnail_url: Some(series.image.url()),
        ..SManga::default()
    }
}

fn to_details(series: &Series<Details>, lang: &str) -> SManga {
    let details = &series.data;
    let mut artists = Vec::new();
    let mut writers = Vec::new();
    for creator in &details.creators {
        if matches!(
            creator.role.as_str(),
            "Localization" | "Localización" | "Publisher"
        ) {
            continue;
        }
        if matches!(creator.role.as_str(), "Illustration" | "Ilustración") {
            artists.push(creator.name.as_str());
        } else {
            writers.push(creator.name.as_str());
        }
    }
    let genres: Vec<String> = details
        .tags
        .iter()
        .map(|tag| tag.name.as_string(lang))
        .filter(|name| !name.is_empty())
        .collect();
    let cover = series.image.url();
    SManga {
        url: series.id.to_string(),
        title: details.title.as_ref().map(|t| t.as_string(lang)),
        thumbnail_url: (!cover.is_empty()).then_some(cover),
        description: Some(details.description.as_string()),
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        genres,
        artist: (!artists.is_empty()).then(|| artists.join(", ")),
        author: (!writers.is_empty()).then(|| writers.join(", ")),
        status: if details.is_completed == Some(true) {
            2
        } else {
            1
        },
        reading_mode: Some(ReadingMode::LongStrip),
        initialized: true,
        ..SManga::default()
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "SChapter.chapter_number is f32 (ADR-010)"
)]
fn to_chapter_number(ord: i64) -> f32 {
    ord as f32
}

fn timestamp(value: Option<&str>) -> i64 {
    let Some(value) = value else {
        return 0;
    };
    chrono::DateTime::parse_from_rfc3339(value).map_or_else(
        |_| {
            let trimmed = value.split('.').next().unwrap_or(value);
            let trimmed = trimmed.split('+').next().unwrap_or(trimmed);
            let trimmed = trimmed.split('Z').next().unwrap_or(trimmed);
            NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M:%S")
                .map_or(0, |naive| naive.and_utc().timestamp_millis())
        },
        |dt| dt.timestamp_millis(),
    )
}

fn encode_component(value: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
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

#[async_trait]
impl Source for Manta {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list(self.lang()))
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(preference_list(self.lang(), self.show_locked()))
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(enabled) = value
            && let Ok(mut guard) = self.show_locked.lock()
        {
            *guard = enabled;
        }
        Ok(preference_list(self.lang(), self.show_locked()))
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let response: Response<Vec<Series<Title>>> = self
            .fetch_json(format!(
                "{API_HOST}/manta/v1/search/series?lang={}&cat=New",
                self.lang()
            ))
            .await?;
        Ok(MangasPage {
            mangas: response
                .data
                .iter()
                .map(|series| to_manga(series, self.lang()))
                .collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = self.search_url(query, changes);
        let response: Response<Vec<Series<Title>>> = self.fetch_json(url).await?;
        Ok(MangasPage {
            mangas: response
                .data
                .iter()
                .map(|series| to_manga(series, self.lang()))
                .collect(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response: Response<Series<Details>> = self
            .fetch_json(format!(
                "{API_HOST}/front/v1/series/{}?lang={}",
                manga.url,
                self.lang()
            ))
            .await?;
        let series = response.data;
        let show_locked = self.show_locked();
        let mut chapters = series
            .episodes
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter(|episode| {
                show_locked || !episode.lock_data.as_ref().is_some_and(LockData::is_locked)
            })
            .map(|episode| episode.chapter(self.lang()))
            .collect::<Vec<_>>();
        chapters.reverse();
        Ok(MangaUpdate {
            manga: to_details(&series, self.lang()),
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
            manga.map(|manga| format!("{}/series/{}", self.base_url(), manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{}/episodes/{}", self.base_url(), chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response: Response<Episode> = self
            .fetch_json(format!(
                "{API_HOST}/front/v1/episodes/{}?lang={}",
                chapter.url,
                self.lang()
            ))
            .await?;
        let images: Vec<String> = response
            .data
            .cut_images
            .unwrap_or_default()
            .into_iter()
            .map(|image| image.download_url)
            .collect();
        let previews: Vec<String> = images
            .iter()
            .filter(|url| !url.contains(BLACK_IMAGE_MARKER))
            .cloned()
            .collect();
        let mut pages = previews
            .iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url.clone()),
                music_key: None,
            })
            .collect::<Vec<_>>();
        if previews.len() < images.len() {
            pages.push(Page {
                index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(self.preview_end_url()),
                music_key: None,
            });
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_fall_back_to_the_other_language() {
        let name = Name {
            en: Some("Romantasy".to_owned()),
            es: None,
        };
        assert_eq!(name.as_string("es"), "Romantasy");
        assert_eq!(name.as_string("en"), "Romantasy");
        let name = Name {
            en: None,
            es: Some("Histórico".to_owned()),
        };
        assert_eq!(name.as_string("en"), "Histórico");
    }

    #[test]
    fn timestamps_parse_rfc3339_utc() {
        assert_eq!(
            timestamp(Some("2026-12-05T05:00:00.000Z")),
            1_796_446_800_000
        );
        assert_eq!(timestamp(None), 0);
    }

    #[test]
    fn episode_names_mark_locked_chapters() {
        let episode = Episode {
            id: 1,
            ord: 14,
            data: Some(EpisodeData {
                title: Some("Episode 13".to_owned()),
            }),
            lock_data: Some(LockData { state: Some(50) }),
            open_at: None,
            created_at: None,
            cut_images: None,
        };
        assert_eq!(episode.name("en"), "Episode 13 🔒");
        let unlocked = Episode {
            lock_data: Some(LockData { state: Some(110) }),
            ..episode
        };
        assert_eq!(unlocked.name("en"), "Episode 13");
        let untitled = Episode {
            data: None,
            lock_data: None,
            ..unlocked
        };
        assert_eq!(untitled.name("es"), "Episodio 14");
    }

    #[test]
    fn search_urls_place_the_category_or_query_after_the_language() {
        let source = Manta::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(
            source.search_url("love", &[]),
            "https://manta.net/manta/v1/search/series?lang=en&q=love"
        );
        let change = FilterChange {
            position: 2,
            select_state: Some(1),
            ..FilterChange::default()
        };
        assert_eq!(
            source.search_url("", &[change]),
            "https://manta.net/manta/v1/search/series?lang=en&tagId=288"
        );
    }

    #[test]
    fn preview_pages_are_preview_only() {
        let source = Manta::new("es", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(
            source.preview_end_url(),
            "http://tachiyomi-lib-textinterceptor/Fin%20de%20la%20vista%20previa%20del%20cap%C3%ADtulo/Compra%20e%20inicia%20sesi%C3%B3n%20con%20WebView%20y%20borra%20la%20cach%C3%A9%20del%20cap%C3%ADtulo%20para%20leer%20completo"
        );
    }

    #[test]
    fn manga_and_chapter_urls_use_the_web_base() {
        let manga = SManga {
            url: "4073".to_owned(),
            ..SManga::default()
        };
        let chapter = SChapter {
            url: "233981".to_owned(),
            ..SChapter::default()
        };
        let source = Manta::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        let base = source.base_url();
        assert_eq!(
            format!("{base}/series/{}", manga.url),
            "https://manta.net/en/series/4073"
        );
        assert_eq!(
            format!("{base}/episodes/{}", chapter.url),
            "https://manta.net/en/episodes/233981"
        );
    }

    #[test]
    fn cover_falls_back_to_the_next_size() {
        let cover = Cover {
            size_480: None,
            size_720: Some(Image {
                download_url: "https://x/720.jpg".to_owned(),
            }),
            size_full: None,
            square_480: None,
        };
        assert_eq!(cover.url(), "https://x/720.jpg");
        let cover = Cover {
            size_480: None,
            size_720: None,
            size_full: None,
            square_480: None,
        };
        assert_eq!(cover.url(), "");
    }

    #[test]
    fn query_values_are_encoded_like_okhttp() {
        assert_eq!(encode_component("a b\n"), "a%20b%0A");
    }
}
