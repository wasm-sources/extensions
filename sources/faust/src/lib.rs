#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod filters;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, SChapter, SManga, SortSelection, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Serialize;

use crate::dto::{ChapterResponseList, SMangaDto, SearchResponseDto};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://faust-web.com";
const API_URL: &str = "https://faust-web.com/api";
const SITE_GENRES_PREF: &str = "site_hidden_genres";
const SITE_GENRES_PREF_SUM: &str = "\n\nⓘЦі категорії завжди будуть приховані в 'Популярне', 'Новинки' та 'Фільтр'.\n\nⓘЯкщо список категорій порожній, зайдіть 'Огляд' -> 'Джерела' -> Faust -> 'Фільтр' та натисніть 'Скинути'";

pub struct Faust {
    info: SourceInfo,
    net: Net,
    now: Clock,
    hidden_genres: Mutex<Vec<String>>,
    hidden_titles: Mutex<Option<String>>,
}

#[derive(Serialize)]
struct SearchBody<'a> {
    #[serde(rename = "searchQuery", skip_serializing_if = "Option::is_none")]
    search_query: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    page: Option<i32>,
    #[serde(rename = "pageSize", skip_serializing_if = "Option::is_none")]
    page_size: Option<i32>,
    #[serde(rename = "sortBy", skip_serializing_if = "Option::is_none")]
    sort_by: Option<String>,
    #[serde(rename = "mangaType", skip_serializing_if = "Option::is_none")]
    manga_type: Option<String>,
    #[serde(rename = "translationStatus", skip_serializing_if = "Option::is_none")]
    translation_status: Option<String>,
    #[serde(rename = "publicationStatus", skip_serializing_if = "Option::is_none")]
    publication_status: Option<String>,
    #[serde(rename = "ageBracket", skip_serializing_if = "Option::is_none")]
    age_bracket: Option<String>,
    #[serde(rename = "yearFrom", skip_serializing_if = "Option::is_none")]
    year_from: Option<String>,
    #[serde(rename = "yearTo", skip_serializing_if = "Option::is_none")]
    year_to: Option<String>,
    #[serde(rename = "minChapters", skip_serializing_if = "Option::is_none")]
    min_chapters: Option<String>,
    #[serde(rename = "maxChapters", skip_serializing_if = "Option::is_none")]
    max_chapters: Option<String>,
    #[serde(rename = "genreIds", skip_serializing_if = "Option::is_none")]
    genre_ids: Option<Vec<String>>,
    #[serde(rename = "excludeGenreIds", skip_serializing_if = "Option::is_none")]
    exclude_genre_ids: Option<Vec<String>>,
    #[serde(rename = "tagIds", skip_serializing_if = "Option::is_none")]
    tag_ids: Option<Vec<String>>,
    #[serde(rename = "excludeTagIds", skip_serializing_if = "Option::is_none")]
    exclude_tag_ids: Option<Vec<String>>,
}

impl Faust {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 4_199_586_547_771_751_025,
                name: "Faust".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Faust ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            hidden_genres: Mutex::new(Vec::new()),
            hidden_titles: Mutex::new(None),
        }
    }

    fn hidden_genres(&self) -> Vec<String> {
        self.hidden_genres
            .lock()
            .map_or_else(|_| Vec::new(), |guard| guard.clone())
    }

    async fn search_request(
        &self,
        sort: Option<&str>,
        body: &mut SearchBody<'_>,
    ) -> Result<MangasPage, SourceError> {
        if let Some(sort) = sort {
            body.sort_by = Some(sort.to_owned());
        }
        let payload =
            serde_json::to_vec(body).map_err(|error| SourceError::Other(error.to_string()))?;
        let request = Request::post(format!("{API_URL}/titles/search/library"), payload)
            .header("Content-Type", "application/json");
        let response = self.net.send(request).await?.success()?;
        let data: SearchResponseDto = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        Ok(MangasPage {
            has_next_page: data.total_pages > data.page,
            mangas: data
                .titles
                .iter()
                .map(crate::dto::TitleDto::to_smanga)
                .collect(),
        })
    }

    fn default_sort() -> SortSelection {
        SortSelection {
            index: 1,
            ascending: true,
        }
    }
}

fn select_state(changes: &[FilterChange], position: i32) -> usize {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

fn text_state(changes: &[FilterChange], position: i32, inner: i32) -> Option<String> {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.group_change.as_deref())
        .filter(|change| change.position == inner)
        .and_then(|change| change.text_state.clone())
        .filter(|text| !text.is_empty())
}

fn check_range(input: Option<&str>, min: i32, max: i32, fallback: i32) -> String {
    let value = input
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .and_then(|text| text.parse::<i32>().ok())
        .unwrap_or(fallback);
    if value < min || value > max {
        min.to_string()
    } else {
        value.to_string()
    }
}

fn check_max_range(input: Option<&str>, min: i32, max: i32) -> String {
    let value = input
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .and_then(|text| text.parse::<i32>().ok())
        .unwrap_or(max);
    if value < min || value > max {
        max.to_string()
    } else {
        value.to_string()
    }
}

fn selected_value(values: &[(&'static str, &'static str)], index: usize) -> Option<String> {
    let value = filters::value_at(values, index);
    if value.is_empty() {
        None
    } else {
        Some(value.to_owned())
    }
}

fn chapter_pieces(url: &str) -> (String, String) {
    let (chapter_slug, series_slug) = url
        .split_once('/')
        .map_or((url, ""), |(chapter, series)| (chapter, series));
    (chapter_slug.to_owned(), series_slug.to_owned())
}

#[async_trait]
impl Source for Faust {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut list = filters::filter_list();
        list.push(Filter::Separator {
            name: String::new(),
        });
        list.push(Filter::Header {
            name: "Натисніть «Скинути», щоб завантажити фільтри".to_owned(),
        });
        Ok(list)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let hidden = self.hidden_genres();
        let titles = self
            .hidden_titles
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
            .unwrap_or_else(|| "Не вибрано".to_owned());
        Ok(vec![Preference::MultiSelectListPreference {
            key: Some(SITE_GENRES_PREF.to_owned()),
            title: Some("Приховані категорії".to_owned()),
            summary: Some(format!("{titles}{SITE_GENRES_PREF_SUM}")),
            visible: true,
            enabled: true,
            current_value: Some(hidden),
            default: Some(Vec::new()),
            dialog_title: Some("Виберіть категорії які потрібно сховати".to_owned()),
            dialog_message: None,
            entries: Vec::new(),
            entry_values: Vec::new(),
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Multi(values) = value
        {
            if let Ok(mut guard) = self.hidden_titles.lock() {
                *guard = Some("Не вибрано".to_owned());
            }
            if let Ok(mut guard) = self.hidden_genres.lock() {
                *guard = values;
            }
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut body = SearchBody {
            search_query: Some(""),
            page: Some(page),
            page_size: Some(30),
            sort_by: None,
            manga_type: None,
            translation_status: None,
            publication_status: None,
            age_bracket: None,
            year_from: None,
            year_to: None,
            min_chapters: None,
            max_chapters: None,
            genre_ids: None,
            exclude_genre_ids: None,
            tag_ids: None,
            exclude_tag_ids: None,
        };
        let hidden = self.hidden_genres();
        if !hidden.is_empty() {
            body.exclude_genre_ids = Some(hidden);
        }
        self.search_request(Some("-popularity"), &mut body).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut body = SearchBody {
            search_query: Some(""),
            page: Some(page),
            page_size: Some(30),
            sort_by: None,
            manga_type: None,
            translation_status: None,
            publication_status: None,
            age_bracket: None,
            year_from: None,
            year_to: None,
            min_chapters: None,
            max_chapters: None,
            genre_ids: None,
            exclude_genre_ids: None,
            tag_ids: None,
            exclude_tag_ids: None,
        };
        let hidden = self.hidden_genres();
        if !hidden.is_empty() {
            body.exclude_genre_ids = Some(hidden);
        }
        self.search_request(Some("+updated"), &mut body).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.sort_state)
            .unwrap_or_else(Self::default_sort);
        let sign = if sort.ascending { "-" } else { "+" };
        let sort_by = format!(
            "{sign}{}",
            filters::value_at(filters::SORTS, usize::try_from(sort.index).unwrap_or(0))
        );
        let year = chrono::DateTime::from_timestamp_millis((self.now)()).map_or(1971, |utc| {
            chrono::Datelike::year(&utc.with_timezone(&chrono::Local)) + 1
        });
        let mut body = SearchBody {
            search_query: Some(query),
            page: Some(page),
            page_size: Some(30),
            sort_by: Some(sort_by),
            manga_type: selected_value(filters::CATEGORIES, select_state(filters, 2)),
            translation_status: selected_value(
                filters::TRANSLATION_STATUSES,
                select_state(filters, 3),
            ),
            publication_status: selected_value(
                filters::PUBLICATION_STATUSES,
                select_state(filters, 4),
            ),
            age_bracket: selected_value(filters::AGE_STATUSES, select_state(filters, 5)),
            year_from: text_state(filters, 9, 0)
                .map(|value| check_range(Some(&value), 1970, year, 1970)),
            year_to: text_state(filters, 9, 1)
                .map(|value| check_max_range(Some(&value), 1970, year)),
            min_chapters: text_state(filters, 7, 0)
                .map(|value| check_range(Some(&value), 0, 3000, 0)),
            max_chapters: text_state(filters, 7, 1)
                .map(|value| check_max_range(Some(&value), 0, 3000)),
            genre_ids: None,
            exclude_genre_ids: None,
            tag_ids: None,
            exclude_tag_ids: None,
        };
        self.search_request(None, &mut body).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _details: bool,
        _chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{API_URL}/titles/{}", manga.url)))
            .await?
            .success()?;
        let data: SMangaDto = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let manga = data.to_smanga();
        let mut chapters = data.make_schapters(&manga.url);
        chapters.reverse();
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/manga/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                let (chapter_slug, series_slug) = chapter_pieces(&chapter.url);
                let pieces: Vec<&str> = chapter_slug.split('-').collect();
                let (Some(a), Some(b), Some(c), Some(d)) =
                    (pieces.first(), pieces.get(1), pieces.get(2), pieces.get(3))
                else {
                    return Err(SourceError::Other(format!(
                        "invalid chapter url {}",
                        chapter.url
                    )));
                };
                Ok(Some(format!(
                    "{BASE_URL}/manga/{series_slug}/{a}-{b}/{c}-{d}"
                )))
            })
            .collect::<Result<Vec<_>, SourceError>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if chapter.memo.get("age").and_then(serde_json::Value::as_str) == Some("AdultsOnly") {
            return Err(SourceError::Other(
                "Для перегляду розділів 18+ необхідно увійти до облікового запису у WebView."
                    .to_owned(),
            ));
        }
        let (chapter_slug, series_slug) = chapter_pieces(&chapter.url);
        let url = format!("{API_URL}/chapters/{chapter_slug}?titleSlug={series_slug}");
        let response = self.net.send(Request::get(url)).await?;
        if !response.is_success() {
            if response.code == 403 && response.text().contains("необхідно увійти") {
                return Err(SourceError::Other(
                    "Для перегляду розділів 18+ необхідно увійти до облікового запису у WebView."
                        .to_owned(),
                ));
            }
            return Err(SourceError::Http {
                code: response.code,
            });
        }
        let data: ChapterResponseList = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        Ok(data
            .pages
            .iter()
            .map(|page| Page {
                index: page.page_number,
                url: String::new(),
                image_url: Some(page.blob_name.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(url))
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
    fn popular_body_omits_nulls_and_the_default_page_size() {
        let body = serde_json::to_string(&SearchBody {
            search_query: Some(""),
            page: Some(1),
            page_size: Some(30),
            sort_by: Some("-popularity".to_owned()),
            manga_type: None,
            translation_status: None,
            publication_status: None,
            age_bracket: None,
            year_from: None,
            year_to: None,
            min_chapters: None,
            max_chapters: None,
            genre_ids: None,
            exclude_genre_ids: None,
            tag_ids: None,
            exclude_tag_ids: None,
        })
        .expect("body");
        assert_eq!(
            body,
            r#"{"searchQuery":"","page":1,"pageSize":30,"sortBy":"-popularity"}"#
        );
    }

    #[test]
    fn ranges_fall_back_to_the_bounds() {
        assert_eq!(check_range(None, 0, 3000, 0), "0");
        assert_eq!(check_range(Some("12"), 0, 3000, 0), "12");
        assert_eq!(check_range(Some("9999"), 0, 3000, 0), "0");
        assert_eq!(check_max_range(Some("9999"), 0, 3000), "3000");
        assert_eq!(check_max_range(None, 0, 3000), "3000");
    }

    #[test]
    fn chapter_pieces_split_slug_and_series() {
        assert_eq!(
            chapter_pieces("tom-5-rozdil-218/series"),
            ("tom-5-rozdil-218".to_owned(), "series".to_owned())
        );
    }
}
