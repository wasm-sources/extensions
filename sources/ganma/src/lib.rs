#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::Datelike as _;
use dto::{
    ChapterResponse, DetailsResponse, FinishedResponseDto, GraphQLEnvelope, HomeDto,
    LatestResponse, SearchResponse, ViewerResponse,
};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://ganma.jp";
const HOME_URL: &str = "https://ganma.jp/web";
const API_URL: &str = "https://ganma.jp/api/graphql";
const SOURCE_ID: i64 = 8_045_942_616_403_978_870;
const HIDE_LOCKED_PREF: &str = "hide_locked";
const DESKTOP_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/153.0.0.0 Safari/537.36";
const READER_UA: &str = "GanmaReader/10.11.0 Android";
const HASH_HOME: &str = "b65659a4a5689bac97168591122219b69ee089d840b0415ace241d0caebee900";
const HASH_DETAIL: &str = "9a1460a42f8d04c70b23bb9ad763d0dbef2eb6f5d05dafca98ca2be8a2bfe867";
const HASH_STORY: &str = "acd460c52a231029d09e1ccca0aa06b99ae8163d5edff661cd64984ebb6dc4c3";
const HASH_READER: &str = "44e35d8af09515a315b06090723b72753828cf799466e3e1d722786844676617";
const HASH_SEARCH: &str = "55c7ca6cce30d8abdb0b32d00ad678ba37c03dd9b4851daf5ab5df5d41ce3ccc";
const HASH_FINISHED: &str = "ade49c46df5ef36f15485df70f656fb14f3261e90863fcd9ffbcc10baf30bc4c";
const HASH_DAY: &str = "f1778757c51a4f8b59d91032096dd11b2071cb4191ca1904744672c814d16a97";
const DAYS: &[&str] = &[
    "MONDAY",
    "TUESDAY",
    "WEDNESDAY",
    "THURSDAY",
    "FRIDAY",
    "SATURDAY",
    "SUNDAY",
    "finished",
];

pub struct Ganma {
    info: SourceInfo,
    net: Net,
    now: Clock,
    hide_locked: Mutex<bool>,
    cursor: Mutex<Option<String>>,
}

impl Ganma {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "GANMA!".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("GANMA! ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(HOME_URL.to_owned()),
            },
            net,
            now,
            hide_locked: Mutex::new(false),
            cursor: Mutex::new(None),
        }
    }

    fn hides_locked(&self) -> bool {
        self.hide_locked.lock().is_ok_and(|guard| *guard)
    }

    fn set_cursor(&self, cursor: Option<String>) {
        if let Ok(mut guard) = self.cursor.lock() {
            *guard = cursor;
        }
    }

    fn cursor(&self) -> Option<String> {
        self.cursor.lock().ok().and_then(|guard| guard.clone())
    }

    fn request(body: Vec<u8>, reader: bool) -> Request {
        Request::post(API_URL, body)
            .header("Content-Type", "application/json")
            .header("User-Agent", if reader { READER_UA } else { DESKTOP_UA })
            .header("X-From", HOME_URL)
    }

    async fn graphql<T: DeserializeOwned>(
        &self,
        body: Vec<u8>,
        reader: bool,
    ) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Self::request(body, reader))
            .await?
            .success()?;
        let envelope: GraphQLEnvelope<T> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        if let Some(errors) = envelope.errors
            && !errors.is_empty()
        {
            return Err(SourceError::Other(
                errors
                    .into_iter()
                    .map(|error| error.message)
                    .collect::<Vec<_>>()
                    .join("\n"),
            ));
        }
        envelope.data.ok_or_else(|| {
            SourceError::Other("GraphQL response is missing the 'data' field".to_owned())
        })
    }

    async fn day_of_week_page(&self, day: &str) -> Result<MangasPage, SourceError> {
        let result: LatestResponse = self
            .graphql(
                graphql_body(
                    "serialMagazinesByDayOfWeek",
                    &day_variables(day, self.cursor().as_deref()),
                    HASH_DAY,
                ),
                false,
            )
            .await?;
        let panels = result.serial_per_day_of_week.panels;
        let mangas = panels
            .edges
            .iter()
            .map(|edge| edge.node.story_info.magazine.to_smanga())
            .collect();
        self.set_cursor(panels.page_info.end_cursor.clone());
        Ok(MangasPage {
            mangas,
            has_next_page: panels.page_info.has_next_page,
        })
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.hides_locked();
        vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF.to_owned()),
            title: Some("Hide Locked Chapters".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: false,
        }]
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

fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned())
}

fn graphql_body(operation: &str, variables: &str, hash: &str) -> Vec<u8> {
    format!(
        "{{\"operationName\":\"{operation}\",\"variables\":{variables},\"extensions\":{{\"persistedQuery\":{{\"version\":1,\"sha256Hash\":\"{hash}\"}}}}}}"
    )
    .into_bytes()
}

fn with_cursor(prefix: &str, after: Option<&str>) -> String {
    match after {
        Some(after) => format!("{prefix},\"after\":{}}}", json_string(after)),
        None => format!("{prefix}}}"),
    }
}

fn day_variables(day: &str, after: Option<&str>) -> String {
    with_cursor(&format!("{{\"dayOfWeek\":\"{day}\""), after)
}

fn search_variables(query: &str, after: Option<&str>) -> String {
    with_cursor(&format!("{{\"keyword\":{}", json_string(query)), after)
}

fn finished_variables(after: Option<&str>) -> String {
    match after {
        Some(after) => format!("{{\"after\":{}}}", json_string(after)),
        None => "{}".to_owned(),
    }
}

fn detail_variables(alias: &str) -> String {
    format!("{{\"magazineIdOrAlias\":{}}}", json_string(alias))
}

fn chapter_variables(alias: &str) -> String {
    format!(
        "{{\"magazineIdOrAlias\":{},\"first\":9999}}",
        json_string(alias)
    )
}

fn viewer_variables(alias: &str, story: &str) -> String {
    format!(
        "{{\"magazineIdOrAlias\":{},\"storyId\":{}}}",
        json_string(alias),
        json_string(story)
    )
}

fn jst_day(now: i64) -> &'static str {
    let shifted = now + 9 * 60 * 60 * 1000;
    match chrono::DateTime::from_timestamp_millis(shifted).map(|date| date.weekday()) {
        Some(chrono::Weekday::Tue) => "TUESDAY",
        Some(chrono::Weekday::Wed) => "WEDNESDAY",
        Some(chrono::Weekday::Thu) => "THURSDAY",
        Some(chrono::Weekday::Fri) => "FRIDAY",
        Some(chrono::Weekday::Sat) => "SATURDAY",
        Some(chrono::Weekday::Sun) => "SUNDAY",
        _ => "MONDAY",
    }
}

fn with_width(url: &str, sign: Option<&str>) -> String {
    let mut base = url.to_owned();
    let mut pairs: Vec<String> = sign
        .unwrap_or_default()
        .split('&')
        .filter(|pair| !pair.is_empty())
        .filter(|pair| pair.split('=').next() != Some("w"))
        .map(str::to_owned)
        .collect();
    pairs.push("w=4999".to_owned());
    if !base.contains('?') {
        base.push('?');
    } else if !base.ends_with('?') && !base.ends_with('&') {
        base.push('&');
    }
    base.push_str(&pairs.join("&"));
    base
}

fn signed_page_url(base: &str, index: i32, sign: &str) -> String {
    with_width(&format!("{base}{index}.jpg"), Some(sign))
}

#[async_trait]
impl Source for Ganma {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "連載作品".to_owned(),
            values: DAYS
                .iter()
                .map(|day| match *day {
                    "MONDAY" => "月曜日",
                    "TUESDAY" => "火曜日",
                    "WEDNESDAY" => "水曜日",
                    "THURSDAY" => "木曜日",
                    "FRIDAY" => "金曜日",
                    "SATURDAY" => "土曜日",
                    "SUNDAY" => "日曜日",
                    _ => "完結",
                })
                .map(str::to_owned)
                .collect(),
            default: 0,
        }])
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
            && let PrefValue::Bool(hide) = value
            && let Ok(mut guard) = self.hide_locked.lock()
        {
            *guard = hide;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let result: HomeDto = self
            .graphql(graphql_body("home", "{}", HASH_HOME), false)
            .await?;
        Ok(MangasPage {
            mangas: result
                .ranking
                .total_ranking
                .iter()
                .map(dto::MangaItemDto::to_smanga)
                .collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        if page == 1 {
            self.set_cursor(None);
        }
        self.day_of_week_page(jst_day((self.now)())).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if page == 1 {
            self.set_cursor(None);
        }
        if !query.trim().is_empty() {
            let result: SearchResponse = self
                .graphql(
                    graphql_body(
                        "magazinesByKeywordSearch",
                        &search_variables(query, self.cursor().as_deref()),
                        HASH_SEARCH,
                    ),
                    false,
                )
                .await?;
            let search = result.search_comic;
            let mangas = search
                .edges
                .iter()
                .map(|edge| edge.node.to_smanga())
                .collect();
            self.set_cursor(search.page_info.end_cursor.clone());
            return Ok(MangasPage {
                mangas,
                has_next_page: search.page_info.has_next_page,
            });
        }
        let category = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .unwrap_or_default();
        let day = DAYS.get(category).copied().unwrap_or("MONDAY");
        if day != "finished" {
            return self.day_of_week_page(day).await;
        }
        let result: FinishedResponseDto = self
            .graphql(
                graphql_body(
                    "finishedMagazines",
                    &finished_variables(self.cursor().as_deref()),
                    HASH_FINISHED,
                ),
                false,
            )
            .await?;
        let magazines = result.magazines_by_category.magazines;
        let mangas = magazines
            .edges
            .iter()
            .map(|edge| edge.node.to_smanga())
            .collect();
        self.set_cursor(magazines.page_info.end_cursor.clone());
        Ok(MangasPage {
            mangas,
            has_next_page: magazines.page_info.has_next_page,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let alias = manga.url.clone();
        let mut details = if fetch_details {
            let result: DetailsResponse = self
                .graphql(
                    graphql_body("magazineDetail", &detail_variables(&alias), HASH_DETAIL),
                    false,
                )
                .await?;
            result.magazine.to_smanga()
        } else {
            manga
        };
        details.initialized = true;
        let chapters = if fetch_chapters {
            let result: ChapterResponse = self
                .graphql(
                    graphql_body("storyInfoList", &chapter_variables(&alias), HASH_STORY),
                    false,
                )
                .await?;
            let hide_locked = self.hides_locked();
            let mut list: Vec<SChapter> = result
                .magazine
                .story_infos
                .edges
                .iter()
                .filter(|edge| !hide_locked || !edge.node.is_locked())
                .map(|edge| edge.node.to_schapter(&alias))
                .collect();
            list.reverse();
            list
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/web/magazine/{}", manga.url));
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            let alias = chapter
                .memo
                .get("alias")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| SourceError::Other("chapter memo has no alias".to_owned()))?;
            chapter_urls.push(Some(format!(
                "{BASE_URL}/web/reader/{alias}/{}/0",
                chapter.url
            )));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let alias = chapter
            .memo
            .get("alias")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| SourceError::Other("chapter memo has no alias".to_owned()))?;
        let desktop = chapter
            .memo
            .get("desktop")
            .and_then(serde_json::Value::as_bool)
            .ok_or_else(|| SourceError::Other("chapter memo has no desktop flag".to_owned()))?;
        let result: ViewerResponse = self
            .graphql(
                graphql_body(
                    "magazineStoryForReader",
                    &viewer_variables(alias, &chapter.url),
                    HASH_READER,
                ),
                !desktop,
            )
            .await?;
        let contents = result.magazine.story_contents;
        if contents.error.is_some() {
            return Err(SourceError::Other(
                "Log in via WebView and get premium or purchase this chapter to read.".to_owned(),
            ));
        }
        let images = contents
            .page_images
            .ok_or_else(|| SourceError::Other("missing viewer images".to_owned()))?;
        let mut pages: Vec<Page> = (1..=images.count)
            .map(|index| Page {
                index: index - 1,
                url: String::new(),
                image_url: Some(signed_page_url(&images.base_url, index, &images.sign)),
                music_key: None,
            })
            .collect();
        if let Some(image) = contents.afterword.and_then(|afterword| afterword.image_url) {
            let index = i32::try_from(pages.len()).unwrap_or(i32::MAX);
            pages.push(Page {
                index,
                url: String::new(),
                image_url: Some(with_width(&image, None)),
                music_key: None,
            });
        }
        Ok(pages)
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
    fn graphql_bodies_are_compact_and_omit_null_variables() {
        assert_eq!(
            String::from_utf8(graphql_body("home", "{}", HASH_HOME)).unwrap(),
            "{\"operationName\":\"home\",\"variables\":{},\"extensions\":{\"persistedQuery\":{\"version\":1,\"sha256Hash\":\"b65659a4a5689bac97168591122219b69ee089d840b0415ace241d0caebee900\"}}}"
        );
        assert_eq!(day_variables("MONDAY", None), "{\"dayOfWeek\":\"MONDAY\"}");
        assert_eq!(
            day_variables("MONDAY", Some("Y3Vyc29yOjE5")),
            "{\"dayOfWeek\":\"MONDAY\",\"after\":\"Y3Vyc29yOjE5\"}"
        );
        assert_eq!(
            chapter_variables("osananajimi"),
            "{\"magazineIdOrAlias\":\"osananajimi\",\"first\":9999}"
        );
    }

    #[test]
    fn jst_weekdays_come_from_the_injected_clock() {
        assert_eq!(jst_day(1_796_610_300_000), "MONDAY");
        assert_eq!(jst_day(1_796_696_700_000), "TUESDAY");
    }

    #[test]
    fn page_urls_replace_the_width_parameter() {
        assert_eq!(
            signed_page_url("https://cdn/", 3, "Policy=x&w=1200&Signature=y"),
            "https://cdn/3.jpg?Policy=x&Signature=y&w=4999"
        );
        assert_eq!(
            signed_page_url("https://cdn/", 1, ""),
            "https://cdn/1.jpg?w=4999"
        );
        assert_eq!(
            with_width("https://cdn/afterword.jpg", None),
            "https://cdn/afterword.jpg?w=4999"
        );
    }
}
