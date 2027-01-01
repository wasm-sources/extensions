#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod filters;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use dto::{CatalogResponseDto, ChapterResponseDto, PagesList, SMangaDto};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use filters::{GENRES, SearchState};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://dgmanga.app";
const API_URL: &str = "https://dgmanga.app/api";
const SOURCE_ID: i64 = 8_158_890_639_660_553_015;
const HIDDEN_GENRES_PREF: &str = "site_hidden_genres";
const HIDE_LICENSED_PREF: &str = "site_hide_licensed";
const HIDDEN_SUMMARY: &str =
    "\nⓘЦі категорії завжди будуть приховані в 'Популярне', 'Новинки' та 'Фільтр'.";
const LICENSED_SUMMARY: &str =
    "\nⓘ При зміні цього параметра необхідно перезапустити програму з повною зупинкою.";
const EMPTY_SUMMARY: &str = "Не вибрано";
const PAGE_SIZE: i32 = 28;

pub struct Dgmanga {
    info: SourceInfo,
    net: Net,
    hidden_genres: Mutex<Vec<String>>,
    hide_licensed: Mutex<bool>,
}

impl Dgmanga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "DGManga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("DGManga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            hidden_genres: Mutex::new(Vec::new()),
            hide_licensed: Mutex::new(false),
        }
    }

    fn hidden_genres(&self) -> Vec<String> {
        self.hidden_genres
            .lock()
            .map_or_else(|_| Vec::new(), |guard| guard.clone())
    }

    fn hides_licensed(&self) -> bool {
        self.hide_licensed.lock().is_ok_and(|guard| *guard)
    }

    async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse response: {error}")))
    }

    async fn catalog(
        &self,
        page: i32,
        sort_by: &str,
        query: Option<&str>,
        changes: Option<&[FilterChange]>,
    ) -> Result<MangasPage, SourceError> {
        let mut params = vec![("page", page.to_string()), ("limit", PAGE_SIZE.to_string())];
        if let Some(query) = query {
            params.push(("q", query.to_owned()));
        }
        if let Some(changes) = changes {
            let mut state = SearchState::new();
            for change in changes {
                state.apply(change);
            }
            params.extend(state.params());
        } else {
            if self.hides_licensed() {
                params.push(("isLicensed", "false".to_owned()));
            }
            params.push(("sort", sort_by.to_owned()));
        }
        let result: CatalogResponseDto = self
            .get_json(&build_url(&format!("{API_URL}/titles"), &params))
            .await?;
        let hidden = self.hidden_genres();
        let mangas = result
            .titles
            .iter()
            .filter_map(|title| title.to_smanga(&hidden))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: result.total_pages > result.page,
        })
    }

    fn genre_summary(&self) -> String {
        let hidden = self.hidden_genres();
        let selected: Vec<&str> = GENRES
            .iter()
            .filter(|(_, value)| hidden.iter().any(|genre| genre == value))
            .map(|(label, _)| *label)
            .collect();
        let joined = if selected.is_empty() {
            EMPTY_SUMMARY.to_owned()
        } else {
            selected.join(", ")
        };
        format!("{joined}{HIDDEN_SUMMARY}")
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let hidden = self.hidden_genres();
        vec![
            Preference::MultiSelectListPreference {
                key: Some(HIDDEN_GENRES_PREF.to_owned()),
                title: Some("Приховані категорії".to_owned()),
                summary: Some(self.genre_summary()),
                visible: true,
                enabled: true,
                current_value: Some(hidden),
                default: Some(Vec::new()),
                dialog_title: Some("Виберіть категорії які потрібно сховати".to_owned()),
                dialog_message: None,
                entries: GENRES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                entry_values: GENRES
                    .iter()
                    .map(|(_, value)| (*value).to_owned())
                    .collect(),
            },
            Preference::SwitchPreference {
                key: Some(HIDE_LICENSED_PREF.to_owned()),
                title: Some("Скривати ліцензовані твори".to_owned()),
                summary: Some(LICENSED_SUMMARY.to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(self.hides_licensed()),
                default: false,
            },
        ]
    }

    async fn fetch_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = std::fmt::Write::write_fmt(&mut out, format_args!("%{byte:02X}"));
        }
    }
    out
}

fn build_url(base: &str, params: &[(&str, String)]) -> String {
    let mut url = base.to_owned();
    for (index, (key, value)) in params.iter().enumerate() {
        url.push(if index == 0 { '?' } else { '&' });
        url.push_str(key);
        url.push('=');
        url.push_str(&query_encode(value));
    }
    url
}

fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
    let mut parts = chapter.url.splitn(3, '/');
    let Some(id) = parts.next() else {
        return Err(SourceError::Other("chapter has no id".to_owned()));
    };
    let Some(number) = parts.next() else {
        return Err(SourceError::Other("chapter has no number".to_owned()));
    };
    let Some(title) = parts.next() else {
        return Err(SourceError::Other("chapter has no title".to_owned()));
    };
    Ok(format!("{BASE_URL}/read/{title}/{number}?chapterId={id}"))
}

#[async_trait]
impl Source for Dgmanga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filter_list())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        match (position, value) {
            (0, PrefValue::Multi(values)) => {
                if let Ok(mut guard) = self.hidden_genres.lock() {
                    *guard = values;
                }
            }
            (1, PrefValue::Bool(hide)) => {
                if let Ok(mut guard) = self.hide_licensed.lock() {
                    *guard = hide;
                }
            }
            _ => {}
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.catalog(page, "popular", None, None).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.catalog(page, "updated", None, None).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.is_empty() && query.chars().count() < 2 {
            return Err(SourceError::Other(
                "Запит має містити щонайменше 2 символи / The query must contain at least 2 characters"
                    .to_owned(),
            ));
        }
        self.catalog(page, "popular", Some(query), Some(filters))
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut details = if fetch_details {
            let result: SMangaDto = self
                .get_json(&format!("{API_URL}/titles/{}", manga.url))
                .await?;
            result.to_smanga()
        } else {
            manga
        };
        details.initialized = true;
        let chapters = if fetch_chapters {
            let result: Vec<ChapterResponseDto> = self
                .get_json(&format!("{API_URL}/chapters/title/{}", details.url))
                .await?;
            result.iter().map(ChapterResponseDto::to_schapter).collect()
        } else {
            chapters
        };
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/title/{}", manga.url));
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            chapter_urls.push(Some(chapter_url(chapter)?));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_id = chapter.url.split('/').next().unwrap_or_default();
        let result: PagesList = self
            .get_json(&format!("{API_URL}/chapters/{chapter_id}"))
            .await?;
        Ok(result
            .pages
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image),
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
        let fetched = self.fetch_file(&self.image_url(page).await?).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_urls_keep_the_original_param_order() {
        assert_eq!(
            build_url(
                "https://dgmanga.app/api/titles",
                &[
                    ("page", "1".to_owned()),
                    ("limit", "28".to_owned()),
                    ("sort", "popular".to_owned()),
                ]
            ),
            "https://dgmanga.app/api/titles?page=1&limit=28&sort=popular"
        );
    }

    #[test]
    fn chapter_urls_use_the_title_segment() {
        let chapter = SChapter {
            url: "6b12d2870c278210c341fad8/66/6935586e5704bbfbef1a3926".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            chapter_url(&chapter).unwrap(),
            "https://dgmanga.app/read/6935586e5704bbfbef1a3926/66?chapterId=6b12d2870c278210c341fad8"
        );
    }

    #[test]
    fn the_genre_summary_lists_selected_labels() {
        let source = Dgmanga::new("uk", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(
            source.genre_summary(),
            format!("Не вибрано{HIDDEN_SUMMARY}")
        );
        if let Ok(mut guard) = source.hidden_genres.lock() {
            *guard = vec!["Драма".to_owned(), "Жахи".to_owned()];
        }
        assert_eq!(
            source.genre_summary(),
            format!("Драма, Жахи{HIDDEN_SUMMARY}")
        );
    }
}
