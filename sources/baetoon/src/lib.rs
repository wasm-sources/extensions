#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod flight;
mod markdown;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::Sender;

use crate::dto::{DetailDto, ReaderDto, SearchDto, to_s_chapters};
use crate::flight::{extract_document, extract_stream, has_keys};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://baetoon.com";
const SOURCE_ID: i64 = 6_907_136_690_809_864_188;

const PREF_CHAPTER_LIST: &str = "pref_chapter_list";
const PREF_PREFERRED_GROUPS: &str = "pref_preferred_groups";
const PREF_BLOCKED_GROUPS: &str = "pref_blocked_groups";
const ONE_PER_GROUP: &str = "group";
const ALL_UPLOADS: &str = "all";
const ONE_PER_CHAPTER: &str = "chapter";

const PREFERRED_SUMMARY: &str = "Source names, comma-separated, as shown on each chapter. One per chapter shows the first listed source that has the chapter, otherwise the one the site opens. Default: none";
const BLOCKED_SUMMARY: &str =
    "Source names, comma-separated. Their uploads are left out of the chapter list";

const SORTS: &[(&str, &str)] = &[
    ("Most Viewed", "most-view"),
    ("Recently Added", "recent-add"),
    ("Latest Updates", "lastest-updates"),
    ("Top Rated", "top-rates"),
    ("Alphabetical (A-Z)", "a-z"),
];

const DETAIL_KEYS: &[&str] = &["id", "title", "chapters"];
const READER_KEYS: &[&str] = &["seriesId", "seriesTitle", "pages"];

struct Prefs {
    chapter_list: String,
    preferred_groups: String,
    blocked_groups: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            chapter_list: ONE_PER_GROUP.to_owned(),
            preferred_groups: String::new(),
            blocked_groups: String::new(),
        }
    }
}

impl Prefs {
    fn groups(raw: &str) -> Vec<String> {
        raw.split(',')
            .map(|group| group.trim().to_lowercase())
            .filter(|group| !group.is_empty())
            .collect()
    }
}

pub struct Baetoon {
    info: SourceInfo,
    net: Net,
    prefs: Mutex<Prefs>,
}

impl Baetoon {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Baetoon".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Baetoon ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            prefs: Mutex::new(Prefs::default()),
        }
    }

    fn mode(&self) -> String {
        self.prefs.lock().map_or_else(
            |_| ONE_PER_GROUP.to_owned(),
            |prefs| prefs.chapter_list.clone(),
        )
    }

    fn group_prefs(&self) -> (Vec<String>, Vec<String>) {
        self.prefs.lock().map_or_else(
            |_| (Vec::new(), Vec::new()),
            |prefs| {
                (
                    Prefs::groups(&prefs.preferred_groups),
                    Prefs::groups(&prefs.blocked_groups),
                )
            },
        )
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let (mode, preferred, blocked) = self.prefs.lock().map_or_else(
            |_| (ONE_PER_GROUP.to_owned(), String::new(), String::new()),
            |prefs| {
                (
                    prefs.chapter_list.clone(),
                    prefs.preferred_groups.clone(),
                    prefs.blocked_groups.clone(),
                )
            },
        );
        vec![
            Preference::ListPreference {
                key: Some(PREF_CHAPTER_LIST.to_owned()),
                title: Some("Chapter list".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(mode.clone()),
                default: Some(ONE_PER_GROUP.to_owned()),
                entries: vec![
                    "One per source".to_owned(),
                    "All uploads, like the site's list".to_owned(),
                    "One per chapter".to_owned(),
                ],
                entry_values: vec![
                    ONE_PER_GROUP.to_owned(),
                    ALL_UPLOADS.to_owned(),
                    ONE_PER_CHAPTER.to_owned(),
                ],
            },
            Preference::EditTextPreference {
                key: Some(PREF_PREFERRED_GROUPS.to_owned()),
                title: Some("Preferred sources".to_owned()),
                summary: Some(PREFERRED_SUMMARY.to_owned()),
                visible: true,
                enabled: mode == ONE_PER_CHAPTER,
                current_value: Some(preferred),
                default: Some(String::new()),
                dialog_title: Some("Preferred sources".to_owned()),
                dialog_message: None,
                text: None,
            },
            Preference::EditTextPreference {
                key: Some(PREF_BLOCKED_GROUPS.to_owned()),
                title: Some("Blocked sources".to_owned()),
                summary: Some(BLOCKED_SUMMARY.to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(blocked),
                default: Some(String::new()),
                dialog_title: Some("Blocked sources".to_owned()),
                dialog_message: None,
                text: None,
            },
        ]
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/title-detail/{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/chapter-detail/{}", chapter.url)
    }

    async fn fetch_rsc<T: DeserializeOwned>(
        &self,
        url: &str,
        predicate: &(dyn Fn(&Value) -> bool + Sync),
    ) -> Result<Option<T>, SourceError> {
        let response = self
            .net
            .send(
                Request::get(with_rsc(url))
                    .header("rsc", "1")
                    .header("X-Requested-With", "XMLHttpRequest"),
            )
            .await?
            .success()?;
        let payloads = if response
            .header("content-type")
            .is_some_and(|value| value.contains("text/x-component"))
        {
            extract_stream(&response.text())
        } else {
            extract_document(&scraper::Html::parse_document(&response.text()))
        };
        payloads
            .find(predicate)
            .map(|value| serde_json::from_value(value))
            .transpose()
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_detail(&self, url: &str) -> Result<DetailDto, SourceError> {
        self.fetch_rsc(url, &has_keys(DETAIL_KEYS))
            .await?
            .ok_or_else(|| SourceError::Other("Title not found".to_owned()))
    }

    async fn fetch_reader(&self, url: &str) -> Result<ReaderDto, SourceError> {
        self.fetch_rsc(url, &has_keys(READER_KEYS))
            .await?
            .ok_or_else(|| SourceError::Other("Chapter not found".to_owned()))
    }

    async fn search_titles(
        &self,
        page: i32,
        sort: &str,
        extra: &[(String, String)],
    ) -> Result<MangasPage, SourceError> {
        let mut params: Vec<(String, String)> = vec![("sort".to_owned(), sort.to_owned())];
        params.extend(extra.iter().cloned());
        params.push(("page".to_owned(), page.to_string()));
        params.push(("limit".to_owned(), "24".to_owned()));
        let url = with_query(&format!("{BASE_URL}/api/titles/search"), &params);
        let response = self
            .net
            .send(
                Request::get(url)
                    .header("X-Requested-With", "XMLHttpRequest")
                    .header("Referer", format!("{BASE_URL}/advanced-search")),
            )
            .await?
            .success()?;
        let result: SearchDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: result
                .data
                .iter()
                .map(crate::dto::TitleDto::to_s_manga)
                .collect(),
            has_next_page: result.pagination.page < result.pagination.total_pages,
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

fn with_rsc(url: &str) -> String {
    if url.contains('?') {
        format!("{url}&_rsc")
    } else {
        format!("{url}?_rsc")
    }
}

fn encode_query_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for &byte in raw.as_bytes() {
        let keep = matches!(
            byte,
            b'A'..=b'Z'
                | b'a'..=b'z'
                | b'0'..=b'9'
                | b'-'
                | b'.'
                | b'_'
                | b'~'
                | b'!'
                | b'$'
                | b'('
                | b')'
                | b'*'
                | b'+'
                | b','
                | b';'
                | b':'
                | b'@'
                | b'/'
                | b'?'
                | b'['
                | b']'
                | b'{'
                | b'}'
                | b'|'
                | b'\\'
                | b'^'
                | b'`'
        );
        if keep {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn with_query(base: &str, params: &[(String, String)]) -> String {
    let mut url = base.to_owned();
    for (index, (name, value)) in params.iter().enumerate() {
        url.push(if index == 0 { '?' } else { '&' });
        url.push_str(&encode_query_component(name));
        url.push('=');
        url.push_str(&encode_query_component(value));
    }
    url
}

fn filter_values(filters: &[FilterChange]) -> (usize, String, String) {
    let mut sort = 0usize;
    let mut author = String::new();
    let mut keyword = String::new();
    for change in filters {
        match change.position {
            0 => {
                if let Some(state) = change
                    .select_state
                    .and_then(|value| usize::try_from(value).ok())
                {
                    sort = state;
                }
            }
            1 => {
                if let Some(text) = &change.text_state {
                    author.clone_from(text);
                }
            }
            2 => {
                if let Some(text) = &change.text_state {
                    keyword.clone_from(text);
                }
            }
            _ => {}
        }
    }
    (sort, author, keyword)
}

fn sort_value(state: usize) -> &'static str {
    SORTS
        .get(state.min(SORTS.len().saturating_sub(1)))
        .map_or("most-view", |(_, value)| *value)
}

fn non_blank(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

#[async_trait]
impl Source for Baetoon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sort by".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Text {
                name: "Author".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "Keyword".to_owned(),
                default: String::new(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Tap 'Reset' to load filters".to_owned(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let Ok(mut prefs) = self.prefs.lock() {
            match (position, value) {
                (0, PrefValue::Text(mode)) => prefs.chapter_list = mode,
                (1, PrefValue::Text(groups)) => prefs.preferred_groups = groups,
                (2, PrefValue::Text(groups)) => prefs.blocked_groups = groups,
                _ => {}
            }
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_titles(page, "most-view", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_titles(page, "lastest-updates", &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let (sort, author, keyword) = filter_values(filters);
        let mut extra: Vec<(String, String)> = Vec::new();
        if !query.trim().is_empty() {
            extra.push(("text".to_owned(), query.trim().to_owned()));
        }
        if let Some(author) = non_blank(&author) {
            extra.push(("author".to_owned(), author));
        }
        if let Some(keyword) = non_blank(&keyword) {
            extra.push(("keywords".to_owned(), keyword));
        }
        self.search_titles(page, sort_value(sort), &extra).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let detail = self.fetch_detail(&Self::manga_url(&manga)).await?;
        let mode = self.mode();
        let (preferred, blocked) = self.group_prefs();
        let chapters = detail
            .chapters
            .iter()
            .flat_map(|chapter| to_s_chapters(chapter, &mode, &preferred, &blocked))
            .collect();
        Ok(MangaUpdate {
            manga: detail.to_s_manga(),
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let reader = self.fetch_reader(&Self::chapter_url(chapter)).await?;
        Ok(reader
            .pages
            .iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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
    fn rsc_urls_get_the_dummy_parameter() {
        assert_eq!(
            with_rsc("https://x.test/title-detail/a"),
            "https://x.test/title-detail/a?_rsc"
        );
        assert_eq!(
            with_rsc("https://x.test/a?b=1"),
            "https://x.test/a?b=1&_rsc"
        );
    }

    #[test]
    fn search_urls_keep_the_parameter_order() {
        let params = vec![
            ("sort".to_owned(), "most-view".to_owned()),
            ("text".to_owned(), "love".to_owned()),
            ("page".to_owned(), "2".to_owned()),
            ("limit".to_owned(), "24".to_owned()),
        ];
        assert_eq!(
            with_query("https://x.test/api/titles/search", &params),
            "https://x.test/api/titles/search?sort=most-view&text=love&page=2&limit=24"
        );
    }

    #[test]
    fn group_lists_are_trimmed_and_lowercased() {
        assert_eq!(
            Prefs::groups(" A, ,B "),
            vec!["a".to_owned(), "b".to_owned()]
        );
        assert_eq!(Prefs::groups(""), Vec::<String>::new());
    }

    #[test]
    fn sort_states_clamp_to_the_known_values() {
        assert_eq!(sort_value(0), "most-view");
        assert_eq!(sort_value(4), "a-z");
        assert_eq!(sort_value(9), "a-z");
    }
}
