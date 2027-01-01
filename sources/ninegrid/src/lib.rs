use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://9grid.cc";
const API_PATH: &str = "/api/external/v1";
const PREF_OVERRIDE_BASE_URL: &str = "overrideBaseUrl";
const PREF_API_KEY: &str = "pref_api_key";
const CUSTOM_URL_TITLE: &str = "Домен";
const CUSTOM_URL_MESSAGE: &str = "Оставьте пустым, чтобы использовать домен по умолчанию";

const SORT_LABELS: &[&str] = &["По популярности", "По новизне", "По названию", "По году"];
const SORT_VALUES: &[&str] = &["popular", "latest", "name", "year"];
const GENRES: &[&str] = &[
    "Adult",
    "Crime",
    "Espionage",
    "Fantasy",
    "Historical",
    "Horror",
    "Humor",
    "Manga",
    "Martial Arts",
    "Math & Science",
    "Military",
    "Mystery",
    "Mythology",
    "Political",
    "Post-Apocalyptic",
    "Psychological",
    "Pulp",
    "Romance",
    "School Life",
    "Sci-Fi",
    "Slice of Life",
    "Spy",
    "Superhero",
    "Supernatural",
    "Thriller",
    "War",
    "Western",
];

#[derive(Deserialize)]
struct SeriesListResponse {
    content: Vec<SeriesDto>,
    page: i32,
    #[serde(rename = "totalPages")]
    total_pages: i32,
}

#[derive(Deserialize)]
struct SeriesDto {
    id: i32,
    name: String,
    description: Option<String>,
    #[serde(rename = "publisherName")]
    publisher_name: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    status: Option<String>,
}

impl SeriesDto {
    fn to_s_manga(&self, api_base: &str) -> SManga {
        SManga {
            url: self.id.to_string(),
            title: Some(self.name.clone()),
            thumbnail_url: Some(format!("{api_base}/series/{}/thumbnail", self.id)),
            description: self.description.clone(),
            author: self.publisher_name.clone(),
            genre: Some(self.genres.join(", ")),
            status: match self.status.as_deref() {
                Some("Continuing") => 1,
                Some("Ended") => 2,
                _ => 0,
            },
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct IssuesResponse {
    issues: Vec<IssueDto>,
}

#[derive(Deserialize)]
struct IssueDto {
    number: String,
    name: Option<String>,
    translations: Vec<TranslationDto>,
}

#[derive(Deserialize)]
struct TranslationDto {
    id: String,
    #[serde(rename = "teamNames", default)]
    team_names: Vec<String>,
    #[serde(rename = "createdAt")]
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct PagesResponse {
    pages: Vec<PageDto>,
}

#[derive(Deserialize)]
struct PageDto {
    index: i32,
    url: String,
}

struct Prefs {
    base_url: String,
    api_key: String,
}

pub struct Ninegrid {
    info: SourceInfo,
    net: Net,
    prefs: Mutex<Prefs>,
}

impl Ninegrid {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = if lang == "ru" {
            5_811_065_998_267_343_017
        } else {
            0
        };
        Self {
            info: SourceInfo {
                id,
                name: "NineGrid".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("NineGrid ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            prefs: Mutex::new(Prefs {
                base_url: BASE_URL.to_owned(),
                api_key: String::new(),
            }),
        }
    }

    fn base_url(&self) -> String {
        self.prefs
            .lock()
            .map_or_else(|_| BASE_URL.to_owned(), |prefs| prefs.base_url.clone())
    }

    fn api_base(&self) -> String {
        format!("{}{API_PATH}", self.base_url())
    }

    fn api_key(&self) -> String {
        self.prefs
            .lock()
            .map_or_else(|_| String::new(), |prefs| prefs.api_key.clone())
    }

    fn request(&self, url: String) -> Request {
        let mut request = Request::get(url).header("Accept", "application/json");
        let key = self.api_key();
        if !key.trim().is_empty() {
            request = request.header("Authorization", format!("Bearer {key}"));
        }
        request
    }

    async fn read<T: serde::de::DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(self.request(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn series_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let data: SeriesListResponse = self.read(url).await?;
        let api_base = self.api_base();
        Ok(MangasPage {
            mangas: data
                .content
                .iter()
                .map(|series| series.to_s_manga(&api_base))
                .collect(),
            has_next_page: data.page + 1 < data.total_pages,
        })
    }

    fn series_url(&self, path: &str, params: &[(&str, String)]) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{}{path}", self.api_base()))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        for (name, value) in params {
            url.query_pairs_mut().append_pair(name, value);
        }
        Ok(url.to_string())
    }

    fn list_url(&self, page: i32, sort: &str) -> Result<String, SourceError> {
        self.series_url(
            "/series",
            &[
                ("page", (page - 1).to_string()),
                ("size", "20".to_owned()),
                ("sort", sort.to_owned()),
            ],
        )
    }

    async fn chapters_of(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let url = format!("{}/series/{}/issues", self.api_base(), manga.url);
        let data: IssuesResponse = self.read(url).await?;
        let mut chapters = Vec::new();
        for issue in &data.issues {
            for translation in &issue.translations {
                chapters.push(chapter_from(issue, translation));
            }
        }
        chapters.reverse();
        Ok(chapters)
    }

    fn preferences_list(&self) -> Vec<Preference> {
        let (base_url, api_key) = self.prefs.lock().map_or_else(
            |_| (BASE_URL.to_owned(), String::new()),
            |prefs| (prefs.base_url.clone(), prefs.api_key.clone()),
        );
        vec![
            Preference::EditTextPreference {
                key: Some(PREF_OVERRIDE_BASE_URL.to_owned()),
                title: Some(CUSTOM_URL_TITLE.to_owned()),
                summary: Some(base_url.clone()),
                visible: true,
                enabled: true,
                current_value: Some(base_url),
                default: Some(BASE_URL.to_owned()),
                dialog_title: Some(CUSTOM_URL_TITLE.to_owned()),
                dialog_message: Some(CUSTOM_URL_MESSAGE.to_owned()),
                text: None,
            },
            Preference::EditTextPreference {
                key: Some(PREF_API_KEY.to_owned()),
                title: Some("API-ключ".to_owned()),
                summary: Some("Для трекинга прогресса".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(api_key),
                default: Some(String::new()),
                dialog_title: None,
                dialog_message: None,
                text: None,
            },
        ]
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

fn chapter_from(issue: &IssueDto, translation: &TranslationDto) -> SChapter {
    let team_label =
        (!translation.team_names.is_empty()).then(|| translation.team_names.join(", "));
    let mut name = format!("#{}", issue.number);
    if let Some(issue_name) = issue.name.as_deref().filter(|name| !name.trim().is_empty()) {
        name.push_str(" — ");
        name.push_str(issue_name);
    }
    if issue.translations.len() > 1
        && let Some(team) = team_label.as_deref()
    {
        name.push_str(" [");
        name.push_str(team);
        name.push(']');
    }
    SChapter {
        url: format!("/translations/{}/pages", translation.id),
        name,
        chapter_number: parse_chapter_number(&issue.number),
        date_upload: translation.created_at.as_deref().map_or(0, parse_date),
        scanlator: team_label,
        ..SChapter::default()
    }
}

fn parse_chapter_number(raw: &str) -> f32 {
    let trimmed = raw.trim_start();
    let lower = trimmed.to_lowercase();
    let value = if let Some(rest) = lower.strip_prefix("annual") {
        format!("1000.{}", rest.trim_start())
    } else {
        raw.to_owned()
    };
    value.parse::<f32>().ok().unwrap_or(-1.0)
}

fn parse_date(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

fn search_change(filters: &[FilterChange], position: i32) -> Option<&FilterChange> {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
}

fn sort_value(filters: &[FilterChange]) -> &'static str {
    let state = search_change(filters, 0)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    SORT_VALUES.get(state).copied().unwrap_or("popular")
}

fn checked_genres(filters: &[FilterChange]) -> Vec<&'static str> {
    let mut state = vec![false; GENRES.len()];
    for change in filters.iter().filter(|change| change.position == 3) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(checked) = inner.check_box_state
            && let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = state.get_mut(index)
        {
            *slot = checked;
        }
    }
    GENRES
        .iter()
        .copied()
        .zip(state)
        .filter_map(|(genre, checked)| checked.then_some(genre))
        .collect()
}

fn sanitize_custom_url(raw: &str, default: &str) -> Option<String> {
    if raw.trim().is_empty() {
        return Some(default.to_owned());
    }
    let url = Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?;
    let port = url.port();
    let default_port = if url.scheme() == "https" { 443 } else { 80 };
    let port = port
        .filter(|port| *port != default_port)
        .map_or_else(String::new, |port| {
            let mut text = String::from(":");
            text.push_str(&port.to_string());
            text
        });
    Some(format!("{}://{host}{port}", url.scheme()))
}

#[async_trait]
impl Source for Ninegrid {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Сортировка".to_owned(),
                values: SORT_LABELS
                    .iter()
                    .map(|label| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Text {
                name: "Издатель".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "Год начала".to_owned(),
                default: String::new(),
            },
            Filter::Group {
                name: "Жанры".to_owned(),
                filters: GENRES
                    .iter()
                    .map(|genre| Filter::CheckBox {
                        name: (*genre).to_owned(),
                        default: false,
                    })
                    .collect(),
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
        if let PrefValue::Text(text) = value
            && let Ok(mut prefs) = self.prefs.lock()
        {
            match position {
                0 => {
                    if let Some(url) = sanitize_custom_url(&text, BASE_URL) {
                        prefs.base_url = url;
                    }
                }
                1 => prefs.api_key = text,
                _ => {}
            }
        }
        Ok(self.preferences_list())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.series_list(self.list_url(page, "popular")?).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.series_list(self.list_url(page, "latest")?).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut params = vec![
            ("page", (page - 1).to_string()),
            ("size", "20".to_owned()),
            ("q", query.to_owned()),
            ("sort", sort_value(filters).to_owned()),
        ];
        if let Some(publisher) = search_change(filters, 1)
            .and_then(|change| change.text_state.as_deref())
            .filter(|text| !text.trim().is_empty())
        {
            params.push(("publisher", publisher.to_owned()));
        }
        if let Some(year) = search_change(filters, 2)
            .and_then(|change| change.text_state.as_deref())
            .filter(|text| !text.trim().is_empty())
        {
            params.push(("year", year.to_owned()));
        }
        for genre in checked_genres(filters) {
            params.push(("genre", genre.to_owned()));
        }
        self.series_list(self.series_url("/series", &params)?).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut manga = if fetch_details {
            let url = format!("{}/series/{}", self.api_base(), manga.url);
            let series: SeriesDto = self.read(url).await?;
            series.to_s_manga(&self.api_base())
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            self.chapters_of(&manga).await?
        } else {
            chapters
        };
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base_url = self.base_url();
        let manga_url = manga.map(|manga| format!("{base_url}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base_url}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{}{}", self.api_base(), chapter.url);
        let data: PagesResponse = self.read(url).await?;
        Ok(data
            .pages
            .into_iter()
            .map(|page| Page {
                index: page.index,
                url: String::new(),
                image_url: Some(page.url),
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
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
    fn annual_chapter_numbers_become_1000() {
        let issue = IssueDto {
            number: "annual 3".to_owned(),
            name: None,
            translations: vec![],
        };
        let translation = TranslationDto {
            id: "t".to_owned(),
            team_names: vec![],
            created_at: None,
        };
        let chapter = chapter_from(&issue, &translation);
        assert_eq!(chapter.chapter_number, 1000.3);
        assert_eq!(chapter.name, "#annual 3");
        assert_eq!(chapter.date_upload, 0);
    }

    #[test]
    fn team_names_join_and_mark_multi_translation_issues() {
        let issue = IssueDto {
            number: "7".to_owned(),
            name: Some("Title".to_owned()),
            translations: vec![],
        };
        let mut issue = issue;
        issue.translations = vec![
            TranslationDto {
                id: "a".to_owned(),
                team_names: vec!["A".to_owned(), "B".to_owned()],
                created_at: Some("2026-01-02T03:04:05Z".to_owned()),
            },
            TranslationDto {
                id: "b".to_owned(),
                team_names: vec![],
                created_at: None,
            },
        ];
        let chapter = chapter_from(&issue, issue.translations.first().unwrap());
        assert_eq!(chapter.name, "#7 — Title [A, B]");
        assert_eq!(chapter.scanlator.as_deref(), Some("A, B"));
        assert_eq!(chapter.date_upload, 1_767_323_045_000);
        assert_eq!(chapter.url, "/translations/a/pages");
    }

    #[test]
    fn custom_urls_are_reduced_to_scheme_host_and_port() {
        assert_eq!(
            sanitize_custom_url("https://example.com/path?q=1", BASE_URL).as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            sanitize_custom_url("http://example.com:8080/x", BASE_URL).as_deref(),
            Some("http://example.com:8080")
        );
        assert_eq!(
            sanitize_custom_url("   ", BASE_URL).as_deref(),
            Some(BASE_URL)
        );
        assert!(sanitize_custom_url("not a url", BASE_URL).is_none());
    }

    #[test]
    fn sort_changes_pick_a_value_and_default_to_popular() {
        assert_eq!(sort_value(&[]), "popular");
        let change = FilterChange {
            position: 0,
            select_state: Some(2),
            ..FilterChange::default()
        };
        assert_eq!(sort_value(&[change]), "name");
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
