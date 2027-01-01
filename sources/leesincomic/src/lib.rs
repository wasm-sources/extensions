mod date;
mod dto;
mod filters;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use serde_json::Map;
use tokio::sync::mpsc::Sender;

use crate::date::parse_api_date;
use crate::dto::{CatalogComic, Chapter, Comic, ComicResponse, ComicsResponse};
use crate::filters::{
    genre_filter, is_completed, is_ongoing, select_state, sort_filter, status_filter,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://leesincomic.com";
const SOURCE_ID: i64 = 6_354_355_596_871_688_542;
const API_KEY: &str = "Leesin_Secret_MySQL_Key_2026";
const OVERRIDE_BASE_URL_PREF: &str = "overrideBaseUrl";
const CATALOG_TTL_MS: i64 = 5 * 60 * 1000;
const FILTER_FETCH_HINT: &str = "Tap 'Reset' to load filters";
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const UNKNOWN: i32 = 0;

pub struct LeesinComic {
    info: SourceInfo,
    net: Net,
    now: Clock,
    base_url: Mutex<String>,
    catalog: Mutex<Option<(i64, Arc<Vec<CatalogComic>>)>>,
    genres: Mutex<Vec<String>>,
}

impl LeesinComic {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "LeesinComic".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("LeesinComic ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            base_url: Mutex::new(BASE_URL.to_owned()),
            catalog: Mutex::new(None),
            genres: Mutex::new(Vec::new()),
        }
    }

    fn base_url(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| BASE_URL.to_owned(), |guard| guard.clone())
    }

    fn request(url: impl Into<String>) -> Request {
        Request::get(url)
            .header("X-API-KEY", API_KEY)
            .header("x-api-key", API_KEY)
    }

    fn cached_catalog(&self) -> Option<Arc<Vec<CatalogComic>>> {
        let now = (self.now)();
        let guard = self.catalog.lock().ok()?;
        let (stamp, comics) = guard.as_ref()?;
        let result = (now - stamp < CATALOG_TTL_MS).then(|| Arc::clone(comics));
        drop(guard);
        result
    }

    async fn fetch_catalog(&self) -> Result<Arc<Vec<CatalogComic>>, SourceError> {
        if let Some(cached) = self.cached_catalog() {
            return Ok(cached);
        }
        let url = format!("{}/api.php?action=get_comics", self.base_url());
        let response = self.net.send(Self::request(url)).await?.success()?;
        let parsed: ComicsResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let comics = Arc::new(parsed.comics);
        if let Ok(mut guard) = self.catalog.lock() {
            *guard = Some(((self.now)(), Arc::clone(&comics)));
        }
        Ok(comics)
    }

    fn genres_of_or_fetch(&self, comics: &[CatalogComic]) -> Vec<String> {
        let cached = self.cached_genres();
        if !cached.is_empty() {
            return cached;
        }
        let genres = Self::genres_of(comics);
        self.store_genres(genres.clone());
        genres
    }

    fn cached_genres(&self) -> Vec<String> {
        self.genres
            .lock()
            .map_or_else(|_| Vec::new(), |guard| guard.clone())
    }

    fn store_genres(&self, genres: Vec<String>) {
        if let Ok(mut guard) = self.genres.lock() {
            *guard = genres;
        }
    }

    fn genres_of(comics: &[CatalogComic]) -> Vec<String> {
        let mut seen: HashMap<String, String> = HashMap::new();
        for comic in comics {
            for genre in &comic.genres {
                let trimmed = genre.trim();
                if !trimmed.is_empty() {
                    seen.entry(trimmed.to_lowercase())
                        .or_insert_with(|| trimmed.to_owned());
                }
            }
        }
        let mut genres: Vec<String> = seen.into_values().collect();
        genres.sort();
        genres
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let base = self.base_url();
        vec![Preference::EditTextPreference {
            key: Some(OVERRIDE_BASE_URL_PREF.to_owned()),
            title: Some("Tên miền tự chọn".to_owned()),
            summary: Some(base.clone()),
            visible: true,
            enabled: true,
            current_value: Some(base),
            default: Some(BASE_URL.to_owned()),
            dialog_title: Some("Tên miền tự chọn".to_owned()),
            dialog_message: Some("Bỏ trống để sử dụng giá trị mặc định".to_owned()),
            text: None,
        }]
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Self::request(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn fix_image_host(url: &str) -> String {
    url.replace("://tachserver.online/", "://tachserver.site/")
}

fn to_manga(comic: &CatalogComic) -> SManga {
    SManga {
        url: format!("/truyen/{}", comic.slug),
        title: Some(comic.title.clone()),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: UNKNOWN,
        thumbnail_url: comic.cover_image.as_deref().map(fix_image_host),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn matches_query(comic: &CatalogComic, query: &str) -> bool {
    comic.title.to_lowercase().contains(query)
        || comic.slug.to_lowercase().contains(query)
        || comic
            .other_names
            .as_deref()
            .is_some_and(|names| names.to_lowercase().contains(query))
}

fn matches_genre(comic: &CatalogComic, genre: &str) -> bool {
    comic
        .genres
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(genre))
}

fn sort_by_views(comics: &mut [&CatalogComic]) {
    comics.sort_by_key(|comic| std::cmp::Reverse(comic.views));
}

fn sort_by_likes(comics: &mut [&CatalogComic]) {
    comics.sort_by_key(|comic| std::cmp::Reverse(comic.likes));
}

fn sort_by_rating(comics: &mut [&CatalogComic]) {
    comics.sort_by(|left, right| right.rating.total_cmp(&left.rating));
}

fn sort_by_updated(comics: &mut [&CatalogComic]) {
    comics.sort_by(|left, right| {
        parse_api_date(right.updated_at.as_deref()).cmp(&parse_api_date(left.updated_at.as_deref()))
    });
}

fn to_page(comics: &[&CatalogComic]) -> MangasPage {
    MangasPage {
        mangas: comics.iter().map(|comic| to_manga(comic)).collect(),
        has_next_page: false,
    }
}

fn format_chapter_number(number: Option<f64>) -> String {
    let Some(number) = number else {
        return "0".to_owned();
    };
    if number.fract() == 0.0 {
        return format!("{number:.0}");
    }
    number.to_string()
}

fn to_chapter(chapter: &Chapter, comic_slug: &str, team: Option<&String>) -> SChapter {
    let number = format_chapter_number(chapter.number());
    let date_source = chapter.created().or_else(|| chapter.updated());
    SChapter {
        url: format!("/truyen/{comic_slug}/chap-{number}"),
        name: chapter
            .title
            .clone()
            .unwrap_or_else(|| format!("Chương {number}")),
        date_upload: parse_api_date(date_source),
        number: chapter
            .number()
            .map(ext_common::metadata::chapter_number_string),
        scanlators: chapter
            .team_name
            .as_ref()
            .or(chapter.team_name_camel.as_ref())
            .filter(|s| !s.trim().is_empty())
            .or(team)
            .cloned()
            .into_iter()
            .collect(),
        stats: ext_common::api::ChapterStats {
            views: chapter.views,
            likes: None,
        },
        chapter_number: chapter.number().map_or(-1.0, to_f32),
        scanlator: None,
        memo: Map::new(),
        ..Default::default()
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "SChapter.chapter_number is f32 (ADR-010)"
)]
fn to_f32(value: f64) -> f32 {
    value as f32
}

fn slug_from_url(url: &str) -> String {
    url.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_owned()
}

fn build_description(comic: &Comic) -> String {
    let mut out = String::new();
    let alt_titles = comic.alt_titles();
    if !alt_titles.is_empty() {
        out.push_str("Tên khác: ");
        out.push_str(&alt_titles.join(" / "));
        out.push_str("\n\n");
    }
    if let Some(summary) = comic
        .summary
        .as_deref()
        .filter(|text| !text.trim().is_empty())
    {
        out.push_str(summary);
    }
    out.trim().to_owned()
}

fn status_of(comic: &Comic) -> i32 {
    if is_ongoing(comic.status.as_deref()) {
        ONGOING
    } else if is_completed(comic.status.as_deref()) {
        COMPLETED
    } else {
        UNKNOWN
    }
}

#[async_trait]
impl Source for LeesinComic {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let genres = self.cached_genres();
        let mut list = Vec::new();
        if !genres.is_empty() {
            list.push(genre_filter(&genres));
        }
        list.push(status_filter());
        list.push(sort_filter());
        if genres.is_empty() {
            list.push(Filter::Separator {
                name: String::new(),
            });
            list.push(Filter::Header {
                name: FILTER_FETCH_HINT.to_owned(),
            });
        }
        Ok(list)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Text(text) = value
            && let Ok(mut guard) = self.base_url.lock()
        {
            let trimmed = text.trim();
            *guard = if trimmed.is_empty() {
                BASE_URL.to_owned()
            } else {
                trimmed.trim_end_matches('/').to_owned()
            };
        }
        self.preferences().await
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let comics = self.fetch_catalog().await?;
        let mut sorted: Vec<&CatalogComic> = comics.iter().collect();
        sort_by_views(&mut sorted);
        Ok(to_page(&sorted))
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let comics = self.fetch_catalog().await?;
        let mut sorted: Vec<&CatalogComic> = comics.iter().collect();
        sort_by_updated(&mut sorted);
        Ok(to_page(&sorted))
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let comics = self.fetch_catalog().await?;
        let genres = self.genres_of_or_fetch(&comics);
        let mut selected: Vec<&CatalogComic> = comics.iter().collect();

        if !query.trim().is_empty() {
            let needle = query.trim().to_lowercase();
            selected.retain(|comic| matches_query(comic, &needle));
        }

        if !genres.is_empty() {
            let state = select_state(filters, 0);
            if let Some(genre) = state.checked_sub(1).and_then(|index| genres.get(index)) {
                selected.retain(|comic| matches_genre(comic, genre));
            }
        }

        let status_position = usize::from(!genres.is_empty());
        match select_state(filters, status_position) {
            1 => selected.retain(|comic| is_ongoing(comic.status.as_deref())),
            2 => selected.retain(|comic| is_completed(comic.status.as_deref())),
            _ => {}
        }

        let sort_position = if genres.is_empty() { 1 } else { 2 };
        match select_state(filters, sort_position) {
            1 => sort_by_likes(&mut selected),
            2 => sort_by_rating(&mut selected),
            3 => sort_by_updated(&mut selected),
            _ => sort_by_views(&mut selected),
        }

        Ok(to_page(&selected))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = slug_from_url(&manga.url);
        let url = format!("{}/api.php?action=get_comic&id={slug}", self.base_url());
        let response = self.net.send(Self::request(url)).await?.success()?;
        let parsed: ComicResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let comic = parsed.comic;

        let mut updated = manga;
        updated.title = Some(comic.title.clone());
        if let Some(cover) = comic.cover_image.as_deref() {
            updated.thumbnail_url = Some(fix_image_host(cover));
        }
        updated.genre = Some(comic.genres.join(", "));
        updated.genres.clone_from(&comic.genres);
        updated.alt_titles = comic
            .alt_titles()
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .collect();
        updated.banner = comic.banner_image.as_deref().map(fix_image_host);
        updated.original_language = comic
            .genres
            .iter()
            .find_map(|g| ext_common::metadata::comic_type_language(g))
            .map(str::to_owned);
        updated.content_rating = (comic.is_18_plus == Some(1)
            || comic.genres.iter().any(|g| g == "18+"))
        .then_some(ext_common::api::ContentRating::Adults);
        updated.rating = comic
            .rating
            .filter(|v| *v > 0.0)
            .and_then(|v| ext_common::metadata::rating_from_scale(v, 5.0, comic.rating_count));
        updated.stats = ext_common::api::MangaStats {
            views: comic.views,
            likes: comic.likes,
            followers: comic.follows,
        };
        let team = comic.team_name.as_ref().filter(|s| !s.trim().is_empty());
        updated.extra_info = team
            .into_iter()
            .map(|v| ext_common::api::ExtraInfo {
                label: "Nhóm dịch".into(),
                value: v.clone(),
            })
            .collect();
        let authors = comic.authors.join(", ");
        updated.author = (!authors.trim().is_empty()).then_some(authors);
        updated.description = Some(build_description(&comic));
        updated.status = status_of(&comic);
        updated.initialized = true;

        let mut chapters: Vec<&Chapter> = comic.chapters.iter().collect();
        chapters.sort_by(|left, right| {
            right
                .number()
                .unwrap_or(0.0)
                .total_cmp(&left.number().unwrap_or(0.0))
        });
        let chapters = chapters
            .into_iter()
            .map(|chapter| to_chapter(chapter, &comic.slug, team))
            .collect();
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
        let base = self.base_url();
        let manga_url = manga.map(|manga| format!("{base}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let segments: Vec<&str> = chapter.url.trim_start_matches('/').split('/').collect();
        let slug = segments
            .get(1)
            .ok_or_else(|| SourceError::Other(format!("Invalid chapter url: {}", chapter.url)))?;
        let chapter_number = segments
            .get(2)
            .map(|segment| segment.strip_prefix("chap-").unwrap_or(segment))
            .ok_or_else(|| SourceError::Other(format!("Invalid chapter url: {}", chapter.url)))?;
        let mut url = format!("{}/api.php?action=get_chapter", self.base_url());
        let _formatted = write!(
            url,
            "&comicSlug={}&chapterNumber={}",
            encode_component(slug),
            encode_component(chapter_number)
        );
        let response = self.net.send(Self::request(url)).await?.success()?;
        let parsed: crate::dto::ChapterResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(parsed
            .chapter
            .images
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(fix_image_host(image)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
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

fn encode_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        let keep = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if keep {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_hosts_are_rewritten_to_the_live_cdn() {
        assert_eq!(
            fix_image_host("https://tachserver.online/cdn3/a.jpg"),
            "https://tachserver.site/cdn3/a.jpg"
        );
        assert_eq!(
            fix_image_host("https://tachserver.site/cdn3/a.jpg"),
            "https://tachserver.site/cdn3/a.jpg"
        );
    }

    #[test]
    fn chapter_numbers_drop_the_decimal_part_when_whole() {
        assert_eq!(format_chapter_number(Some(207.0)), "207");
        assert_eq!(format_chapter_number(Some(17.5)), "17.5");
        assert_eq!(format_chapter_number(None), "0");
    }

    #[test]
    fn slugs_come_from_the_last_url_segment() {
        assert_eq!(
            slug_from_url("/truyen/tuyen-tap-truyen-ngan-bl-manhwa"),
            "tuyen-tap-truyen-ngan-bl-manhwa"
        );
        assert_eq!(slug_from_url("/truyen/a/"), "a");
    }

    #[test]
    fn genres_are_trimmed_deduped_and_sorted() {
        let comics = vec![
            CatalogComic {
                genres: vec!["Manhwa".to_owned(), "Action ".to_owned()],
                ..empty_comic()
            },
            CatalogComic {
                genres: vec!["action".to_owned(), String::new()],
                ..empty_comic()
            },
        ];
        assert_eq!(
            LeesinComic::genres_of(&comics),
            vec!["Action".to_owned(), "Manhwa".to_owned()]
        );
    }

    fn empty_comic() -> CatalogComic {
        CatalogComic {
            slug: String::new(),
            title: String::new(),
            status: None,
            genres: Vec::new(),
            cover_image: None,
            other_names: None,
            updated_at: None,
            views: 0,
            likes: 0,
            rating: 0.0,
        }
    }

    #[test]
    fn query_matching_covers_title_slug_and_other_names() {
        let comic = CatalogComic {
            slug: "love-tattoo".to_owned(),
            title: "Love Tattoo".to_owned(),
            ..empty_comic()
        };
        assert!(matches_query(&comic, "love"));
        assert!(matches_query(&comic, "tattoo"));
        assert!(!matches_query(&comic, "romance"));
    }
}
