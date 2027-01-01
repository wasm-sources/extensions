mod dto;
mod filters;
mod preferences;
mod settings;
mod string_processor;
mod tables;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::Datelike as _;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterResponseItem, MangaDetails, SearchDetails, SearchResponse};
use crate::settings::Settings;
use crate::tables::CATEGORIES;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://zenko.online";
const API_URL: &str = "https://api.zenko.online";
const IMAGE_URL: &str = "https://storage.zenko.online";
const PAGE_SIZE: i32 = 15;
const MIN_YEAR: i32 = 1980;

pub struct Zenko {
    info: SourceInfo,
    net: Net,
    now: Clock,
    settings: Settings,
}

impl Zenko {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 8_431_849_810_637_608_898,
                name: "Zenko".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Zenko ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            settings: Settings::default(),
        }
    }

    fn current_year(&self) -> i32 {
        chrono::DateTime::from_timestamp_millis((self.now)()).map_or(2026, |date| date.year())
    }

    async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn catalog_request(
        &self,
        page: i32,
        sort_by: &str,
        query: Option<&str>,
        changes: Option<&[FilterChange]>,
    ) -> Result<MangasPage, SourceError> {
        let offset = (page - 1) * PAGE_SIZE;
        let mut params: Vec<(&str, String)> = vec![
            ("limit", PAGE_SIZE.to_string()),
            ("offset", offset.to_string()),
        ];
        if let Some(changes) = changes {
            let state = filters::State::new(&self.settings, changes);
            params.push(("sortBy", state.sort_value().to_owned()));
            params.push(("order", state.order().to_owned()));
            push(&mut params, "categories", state.categories());
            push(&mut params, "status", state.statuses());
            push(&mut params, "translationStatus", state.translations());
            push(&mut params, "ageLimit", state.age());
            push(&mut params, "genres", state.genres());
            push(&mut params, "excludeGenres", state.excluded_genres());
            push(&mut params, "tags", state.tags());
            push(&mut params, "excludeTags", state.excluded_tags());
            let year = self.current_year();
            if let Some(from) = state.year_from() {
                params.push(("releaseYearFrom", check_min_range(from, year)));
            }
            if let Some(to) = state.year_to() {
                params.push(("releaseYearTo", check_max_range(to, year)));
            }
        } else {
            let hidden = self.settings.categories();
            let age = self.settings.age();
            let genres = self.settings.genres();
            params.push(("sortBy", sort_by.to_owned()));
            params.push(("order", "DESC".to_owned()));
            if !hidden.is_empty() {
                let visible: Vec<&str> = CATEGORIES
                    .iter()
                    .filter(|(_, value)| !hidden.iter().any(|hidden| hidden == value))
                    .map(|(_, value)| *value)
                    .collect();
                params.push(("categories", visible.join(",")));
            }
            if !age.is_empty() {
                params.push(("ageLimit", age.join(",")));
            }
            if !genres.is_empty() {
                params.push(("excludeGenres", genres.join(",")));
            }
        }
        if let Some(query) = query.filter(|query| !query.is_empty()) {
            params.push(("name", query.to_owned()));
        }
        let url = catalog_url(&params);
        let response: SearchResponse = self.get_json(&url).await?;
        let language = self.settings.language();
        Ok(MangasPage {
            mangas: response
                .data
                .iter()
                .map(|item| search_manga(item, &language))
                .collect(),
            has_next_page: response.meta.has_next_page,
        })
    }

    fn build_preferences(&self) -> Vec<Preference> {
        preferences::build(&self.settings)
    }

    fn suffix_after_titles(url: &str) -> String {
        url.split_once("titles/")
            .map_or_else(|| url.to_owned(), |(_, suffix)| suffix.to_owned())
    }

    async fn fetch_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
        if segments.first() != Some(&"titles") {
            return Ok(None);
        }
        let Some(manga_id) = segments.get(1) else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/titles/{manga_id}"),
            ..SManga::default()
        };
        let update = self.manga_update(manga, Vec::new(), true, false).await?;
        Ok(Some(update.manga))
    }
}

fn push<'a>(params: &mut Vec<(&'a str, String)>, name: &'a str, value: Option<String>) {
    if let Some(value) = value {
        params.push((name, value));
    }
}

fn catalog_url(params: &[(&str, String)]) -> String {
    let query: Vec<String> = params
        .iter()
        .map(|(name, value)| format!("{name}={}", encode_query(value)))
        .collect();
    format!("{API_URL}/titles?{}", query.join("&"))
}

fn encode_query(value: &str) -> String {
    let encoded: String = url::form_urlencoded::byte_serialize(value.as_bytes()).collect();
    encoded.replace('+', "%20")
}

fn check_min_range(input: &str, max: i32) -> String {
    let Some(value) = input.trim().parse::<i32>().ok() else {
        return MIN_YEAR.to_string();
    };
    if !(MIN_YEAR..=max).contains(&value) {
        return MIN_YEAR.to_string();
    }
    value.to_string()
}

fn check_max_range(input: &str, max: i32) -> String {
    let Some(value) = input.trim().parse::<i32>().ok() else {
        return max.to_string();
    };
    if !(MIN_YEAR..=max).contains(&value) {
        return max.to_string();
    }
    value.to_string()
}

fn selected_title(language: &str, eng_name: Option<&str>, name: &str) -> String {
    match (language, eng_name) {
        ("eng", Some(eng)) if !eng.is_empty() => eng.to_owned(),
        _ => name.to_owned(),
    }
}

fn search_manga(item: &SearchDetails, language: &str) -> SManga {
    SManga {
        url: format!("/titles/{}", item.id),
        title: Some(selected_title(
            language,
            item.eng_name.as_deref(),
            &item.name,
        )),
        thumbnail_url: Some(format!("{IMAGE_URL}/{}", item.cover_img)),
        ..SManga::default()
    }
}

fn translation_status(status: &str) -> i32 {
    match status.to_lowercase().as_str() {
        "ongoing" => 1,
        "finished" => 2,
        "paused" => 6,
        "coming_soon" => 8,
        _ => 0,
    }
}

fn extra(item: &MangaDetails) -> Vec<ext_common::api::ExtraInfo> {
    let status = match item.status.as_deref().map(str::to_lowercase).as_deref() {
        Some("coming_soon") => "Скоро",
        Some("ongoing") => "Видається",
        Some("paused") => "Призупинено",
        Some("finished") => "Завершено",
        _ => "Невідомо",
    };
    let total = item
        .total_chapter_count
        .filter(|v| *v > 0)
        .map_or_else(|| "-".into(), |v| v.to_string());
    vec![
        ext_common::api::ExtraInfo {
            label: "Статус тайтлу".into(),
            value: status.into(),
        },
        ext_common::api::ExtraInfo {
            label: "Прогрес перекладу".into(),
            value: format!("{}/{total}", item.chapters_count.unwrap_or_default()),
        },
    ]
}
fn details_manga(item: &MangaDetails, language: &str) -> SManga {
    let mut description = String::new();
    description.push_str(&item.description);
    description.push('\n');
    if language == "ua" {
        description.push_str("\nАльтернативні назви:");
        if let Some(eng) = &item.eng_name {
            let _formatted = write!(description, " {eng},");
        }
        if let Some(original) = &item.original_name {
            let _formatted = write!(description, " {original}");
        }
    }
    if let Some(value) = item.likes_count {
        let _formatted = write!(description, "\nВподобайок: {value} ");
    }
    if let Some(value) = item.views_count {
        let _formatted = write!(description, "\nПереглядів: {value} ");
    }
    if let Some(value) = item.bookmarks_count {
        let _formatted = write!(description, "\nВ закладинках у: {value} ");
    }
    let mut genres: Vec<String> = Vec::new();
    if let Some(age) = item.age_limit.filter(|age| *age != 0) {
        genres.push(format!("{age}+"));
    }
    if let Some(list) = &item.genres {
        genres.extend(list.iter().map(|entry| entry.name.clone()));
    }
    if let Some(list) = &item.tags {
        genres.extend(list.iter().map(|entry| entry.name.clone()));
    }
    SManga {
        url: format!("/titles/{}", item.id),
        title: Some(selected_title(
            language,
            item.eng_name.as_deref(),
            &item.name,
        )),
        thumbnail_url: Some(format!("{IMAGE_URL}/{}", item.cover_img)),
        alt_titles: [
            Some(item.name.clone()),
            item.eng_name.clone(),
            item.original_name.clone(),
        ]
        .into_iter()
        .flatten()
        .collect(),
        stats: ext_common::api::MangaStats {
            views: item.views_count,
            likes: item.likes_count,
            followers: item.bookmarks_count,
        },
        banner: item
            .bg_img
            .as_ref()
            .filter(|v| !v.is_empty())
            .map(|v| format!("{IMAGE_URL}/{v}")),
        extra_info: extra(item),
        external_links: item
            .original_url
            .iter()
            .map(|url| ext_common::api::ExternalLink {
                label: "Оригінал".into(),
                url: url.clone(),
                language: None,
            })
            .collect(),
        description: Some(description),
        genre: Some(genres.join(", ")),
        genres,
        author: item.writers.as_ref().map(|list| {
            list.iter()
                .map(|entry| entry.name.clone())
                .collect::<Vec<_>>()
                .join(", ")
        }),
        artist: item.painters.as_ref().map(|list| {
            list.iter()
                .map(|entry| entry.name.clone())
                .collect::<Vec<_>>()
                .join(", ")
        }),
        status: translation_status(&item.translation_status),
        ..SManga::default()
    }
}

fn chapter_manga(item: &ChapterResponseItem) -> SChapter {
    SChapter {
        url: format!(
            "/titles/{}/{}",
            item.title_id.map_or_else(String::new, |id| id.to_string()),
            item.id
        ),
        name: string_processor::format(item.name.as_deref()),
        number: string_processor::chapter_number(item.name.as_deref()),
        scanlators: item
            .publisher
            .iter()
            .filter_map(|p| p.name.clone())
            .collect(),
        stats: ext_common::api::ChapterStats {
            views: item.views_count,
            likes: item.likes_count,
        },
        chapter_number: string_processor::number(item.name.as_deref()),
        date_upload: item.created_at.map_or(0, |created| created * 1000),
        scanlator: item
            .publisher
            .as_ref()
            .and_then(|publisher| publisher.name.clone()),
        ..SChapter::default()
    }
}

fn chapter_sort_key(item: &ChapterResponseItem) -> f64 {
    let generated = string_processor::generate_id(item.name.as_deref());
    if generated > 0.0 {
        generated
    } else {
        #[expect(
            clippy::as_conversions,
            clippy::cast_precision_loss,
            reason = "chapter ids stay well below 2^53"
        )]
        let id = item.id as f64;
        id
    }
}

#[async_trait]
impl Source for Zenko {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::build(&self.settings))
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
            (0, PrefValue::Text(language)) => self.settings.set_language(&language),
            (1, PrefValue::Multi(values)) => self.settings.set_age(values),
            (2, PrefValue::Multi(values)) => self.settings.set_genres(values),
            (3, PrefValue::Multi(values)) => self.settings.set_categories(values),
            _ => {}
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.catalog_request(page, "viewsCount", None, None).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.catalog_request(page, "lastChapterCreatedAt", None, None)
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = Url::parse(query)
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https"))
        {
            let manga = self.fetch_manga_by_url(&url).await?;
            return Ok(MangasPage {
                mangas: manga.into_iter().collect(),
                has_next_page: false,
            });
        }
        if !query.is_empty() && query.chars().count() < 2 {
            return Err(SourceError::Other(
                "Запит має містити щонайменше 2 символи / The query must contain at least 2 characters"
                    .to_owned(),
            ));
        }
        self.catalog_request(page, "viewsCount", Some(query), Some(changes))
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_id = Self::suffix_after_titles(&manga.url);
        let language = self.settings.language();
        let details = if fetch_details {
            let data: MangaDetails = self
                .get_json(&format!("{API_URL}/titles/{manga_id}"))
                .await?;
            let mut details = details_manga(&data, &language);
            details.initialized = true;
            details
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            let mut data: Vec<ChapterResponseItem> = self
                .get_json(&format!("{API_URL}/titles/{manga_id}/chapters"))
                .await?;
            data.sort_by(|left, right| {
                chapter_sort_key(right)
                    .partial_cmp(&chapter_sort_key(left))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            data.iter().map(chapter_manga).collect()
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
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_id = Self::suffix_after_titles(&chapter.url)
            .split_once('/')
            .map(|(_, id)| id.to_owned())
            .ok_or_else(|| SourceError::Other("Missing chapter ID".to_owned()))?;
        let data: ChapterResponseItem = self
            .get_json(&format!("{API_URL}/chapters/{chapter_id}"))
            .await?;
        Ok(data
            .pages
            .unwrap_or_default()
            .into_iter()
            .map(|page| Page {
                index: page.order,
                url: String::new(),
                image_url: Some(format!("{IMAGE_URL}/{}", page.content)),
                music_key: None,
            })
            .collect())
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
    fn builds_catalog_urls_in_the_original_order() {
        let params = vec![
            ("limit", "15".to_owned()),
            ("offset", "0".to_owned()),
            ("sortBy", "viewsCount".to_owned()),
            ("order", "DESC".to_owned()),
            (
                "categories",
                "MANGA_UA,MANGA,MANHVA,MANHUA,WESTERN_COMICS,COMICS,OTHER".to_owned(),
            ),
        ];
        assert_eq!(
            catalog_url(&params),
            "https://api.zenko.online/titles?limit=15&offset=0&sortBy=viewsCount&order=DESC&categories=MANGA_UA%2CMANGA%2CMANHVA%2CMANHUA%2CWESTERN_COMICS%2CCOMICS%2COTHER"
        );
    }

    #[test]
    fn clamps_year_range_values() {
        assert_eq!(check_min_range("2020", 2026), "2020");
        assert_eq!(check_min_range("1900", 2026), "1980");
        assert_eq!(check_min_range("", 2026), "1980");
        assert_eq!(check_max_range("2030", 2026), "2026");
        assert_eq!(check_max_range("nope", 2026), "2026");
    }

    #[test]
    fn picks_the_english_title_only_when_selected() {
        assert_eq!(
            selected_title("ua", Some("Lost in the Cloud"), "Хмара"),
            "Хмара"
        );
        assert_eq!(
            selected_title("eng", Some("Lost in the Cloud"), "Хмара"),
            "Lost in the Cloud"
        );
        assert_eq!(selected_title("eng", Some(""), "Хмара"), "Хмара");
    }

    #[test]
    fn chapter_urls_keep_the_title_id() {
        let chapter = SChapter {
            url: "/titles/74/92167".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(Zenko::suffix_after_titles(&chapter.url), "74/92167");
    }

    #[test]
    fn encodes_query_values_like_okhttp() {
        assert_eq!(encode_query("love"), "love");
        assert_eq!(encode_query("a b"), "a%20b");
        assert_eq!(encode_query("a,b"), "a%2Cb");
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
