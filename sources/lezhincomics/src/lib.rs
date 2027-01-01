mod dto;
mod filters;
mod markdown;
mod parse;
mod rsc;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Datelike, FixedOffset, TimeZone, Weekday};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use tokio::sync::mpsc::Sender;

use crate::dto::{ChapterGroup, Comic, ComicItem, PageDto, Ranking, ResultDto, Viewer, Volume};
use crate::filters::{ListChoice, PREF_SHOW_LOCKED};
use crate::parse::{apply_details, episode_to_schapter, summary_to_smanga, volume_to_schapter};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

static RANKING_CURSOR: std::sync::LazyLock<std::sync::Mutex<Option<String>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(None));

const BASE_URL: &str = "https://lezhin.jp";
const SOURCE_ID: i64 = 476_120_767_513_598_618;
const PAGE_SIZE: i32 = 30;
const ALL_GENRE: &str = "01jpa35r8sspwk9zw6gz3je678";
const SERIALIZATION_PAGE_SIZE: i32 = 90;
const CHAPTERS_PAGE_SIZE: i32 = 500;

pub struct Lezhincomics {
    info: SourceInfo,
    net: Net,
    now: Clock,
    show_locked: std::sync::Mutex<bool>,
}

impl Lezhincomics {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Lezhin Comics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Lezhin Comics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            show_locked: std::sync::Mutex::new(false),
        }
    }

    fn api_url() -> String {
        format!("{BASE_URL}/api")
    }

    fn shows_locked(&self) -> bool {
        self.show_locked.lock().is_ok_and(|locked| *locked)
    }

    fn preferences_list(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(PREF_SHOW_LOCKED.to_owned()),
            title: Some("有料エピソードを表示".to_owned()),
            summary: Some("購入が必要なエピソードと巻を🔒付きで一覧に表示します".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.shows_locked()),
            default: false,
        }]
    }

    async fn get(&self, url: String) -> Result<Response, SourceError> {
        self.net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()
    }

    async fn ranking(&self, page: i32, kind: &str, genre: &str) -> Result<MangasPage, SourceError> {
        if page == 1 {
            Self::store_cursor(None);
        }
        let cursor = Self::cursor();
        let mut params: Vec<(&str, String)> = Vec::new();
        if let Some(cursor) = cursor {
            params.push(("cursor", cursor));
        }
        params.push(("genre_hash_id", genre.to_owned()));
        params.push(("type", kind.to_owned()));
        params.push(("page_size", PAGE_SIZE.to_string()));
        let response: ResultDto<PageDto<Ranking>> = serde_json::from_str(
            &self
                .get(format!(
                    "{}/ranking?{}",
                    Self::api_url(),
                    encode_params(&params)
                ))
                .await?
                .text(),
        )
        .map_err(invalid("ranking"))?;
        let page_data = response.results;
        Self::store_cursor(page_data.pagination.next.clone());
        let mangas = page_data
            .data
            .iter()
            .filter_map(|ranking| ranking.comic.to_summary())
            .map(|summary| summary_to_smanga(&summary))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: page_data.pagination.has_next_page(),
        })
    }

    fn cursor() -> Option<String> {
        RANKING_CURSOR.lock().ok().and_then(|guard| guard.clone())
    }

    fn store_cursor(cursor: Option<String>) {
        if let Ok(mut guard) = RANKING_CURSOR.lock() {
            *guard = cursor;
        }
    }

    async fn serialization(&self, week_day: &str) -> Result<MangasPage, SourceError> {
        let params = [
            ("page_size", SERIALIZATION_PAGE_SIZE.to_string()),
            ("week_day", week_day.to_owned()),
        ];
        let response: ResultDto<PageDto<ComicItem>> = serde_json::from_str(
            &self
                .get(format!(
                    "{}/serialization/list?{}",
                    Self::api_url(),
                    encode_params(&params)
                ))
                .await?
                .text(),
        )
        .map_err(invalid("serialization"))?;
        Ok(MangasPage {
            mangas: response
                .results
                .data
                .iter()
                .filter_map(ComicItem::to_summary)
                .map(|summary| summary_to_smanga(&summary))
                .collect(),
            has_next_page: false,
        })
    }

    async fn search(&self, page: i32, query: &str, kind: &str) -> Result<MangasPage, SourceError> {
        let params = [
            ("keyword", query.to_owned()),
            ("search_type", kind.to_owned()),
            ("page", page.to_string()),
            ("page_size", PAGE_SIZE.to_string()),
        ];
        let response: ResultDto<PageDto<ComicItem>> = serde_json::from_str(
            &self
                .get(format!(
                    "{}/search?{}",
                    Self::api_url(),
                    encode_params(&params)
                ))
                .await?
                .text(),
        )
        .map_err(invalid("search"))?;
        Ok(MangasPage {
            mangas: response
                .results
                .data
                .iter()
                .filter_map(ComicItem::to_summary)
                .map(|summary| summary_to_smanga(&summary))
                .collect(),
            has_next_page: response.results.pagination.has_next_page(),
        })
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/comic/{}", encode_path_segment(&manga.url))
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}/comic/{}/viewer", encode_path(&chapter.url))
    }

    async fn comic(&self, manga: &SManga) -> Result<Option<Comic>, SourceError> {
        let response = self
            .net
            .send(
                Request::get(Self::manga_url(manga))
                    .header("X-Requested-With", "XMLHttpRequest")
                    .header("RSC", "1"),
            )
            .await?
            .success()?;
        let Some(detail) = rsc::find_object_with_key(&response.text(), "comicDetailData") else {
            return Err(SourceError::Other("comic detail missing".to_owned()));
        };
        if detail.as_object().is_none_or(serde_json::Map::is_empty) {
            return Ok(None);
        }
        serde_json::from_value(detail)
            .map(Some)
            .map_err(invalid("comic"))
    }

    async fn details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        self.comic(manga).await?.map_or_else(
            || {
                Err(SourceError::Other(
                    "作品が見つかりません。別のソースへ移行してください".to_owned(),
                ))
            },
            |comic| {
                let mut updated = manga.clone();
                apply_details(&comic, &mut updated);
                updated.initialized = true;
                Ok(updated)
            },
        )
    }

    async fn all_pages<T: serde::de::DeserializeOwned>(
        &self,
        manga: &SManga,
        path: &str,
    ) -> Result<Vec<T>, SourceError> {
        let mut items = Vec::new();
        let mut page = 1;
        loop {
            let params = [
                ("page", page.to_string()),
                ("page_size", CHAPTERS_PAGE_SIZE.to_string()),
            ];
            let url = format!(
                "{}/comic/{}/{path}?{}",
                Self::api_url(),
                encode_path_segment(&manga.url),
                encode_params(&params)
            );
            let response = self.get(url).await?;
            let parsed: ResultDto<PageDto<T>> =
                serde_json::from_str(&response.text()).map_err(invalid("chapter list"))?;
            let page_data = parsed.results;
            let has_next = page_data.pagination.has_next_page();
            items.extend(page_data.data);
            if !has_next {
                break;
            }
            page += 1;
        }
        Ok(items)
    }

    async fn chapters(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let groups: Vec<ChapterGroup> = self.all_pages(manga, "all-chapters").await?;
        let volumes: Vec<Volume> = self.all_pages(manga, "volumes").await?;
        let show_locked = self.shows_locked();
        let mut chapters: Vec<SChapter> = groups
            .iter()
            .flat_map(|group| group.chapters.iter())
            .filter(|episode| show_locked || !episode.is_locked())
            .map(|episode| episode_to_schapter(episode, &manga.url))
            .collect();
        chapters.extend(
            volumes
                .iter()
                .filter(|volume| show_locked || !volume.is_locked() || volume.is_trial())
                .map(|volume| volume_to_schapter(volume, &manga.url, manga.title.as_deref())),
        );
        chapters.reverse();
        Ok(chapters)
    }

    async fn viewer(&self, chapter: &str) -> Result<Vec<String>, SourceError> {
        let url = format!("{}/comic/{}/viewer", Self::api_url(), encode_path(chapter));
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?;
        if response.code == 400 {
            let error: dto::Error = serde_json::from_str(&response.text())
                .map_err(|_error| SourceError::Other("not_purchased".to_owned()))?;
            if error.message == "not_purchased" {
                return Ok(Vec::new());
            }
            return Err(SourceError::Other(error.message));
        }
        let parsed: ResultDto<Viewer> =
            serde_json::from_str(&response.success()?.text()).map_err(invalid("viewer"))?;
        Ok(parsed
            .results
            .images
            .into_iter()
            .map(|image| image.url)
            .collect())
    }

    fn week_day(now: i64) -> &'static str {
        let Some(jst) = FixedOffset::east_opt(9 * 3600) else {
            return "mon";
        };
        let Some(datetime) = DateTime::from_timestamp_millis(now) else {
            return "mon";
        };
        match jst
            .timestamp_millis_opt(datetime.timestamp_millis())
            .single()
        {
            Some(local) => match local.weekday() {
                Weekday::Mon => "mon",
                Weekday::Tue => "tue",
                Weekday::Wed => "wed",
                Weekday::Thu => "thu",
                Weekday::Fri => "fri",
                Weekday::Sat => "sat",
                Weekday::Sun => "sun",
            },
            None => "mon",
        }
    }
}

fn invalid(what: &str) -> impl Fn(serde_json::Error) -> SourceError + '_ {
    move |error| SourceError::Other(format!("invalid {what} response: {error}"))
}

fn encode_params(params: &[(&str, String)]) -> String {
    params
        .iter()
        .map(|(key, value)| format!("{}={}", encode_component(key), encode_component(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn encode_component(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

fn encode_path(value: &str) -> String {
    value
        .split('/')
        .map(encode_path_segment)
        .collect::<Vec<_>>()
        .join("/")
}

fn encode_path_segment(value: &str) -> String {
    const KEEP: &[u8] = b"-._~!$&'()*+,;=:@";
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || KEEP.contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _formatted = std::fmt::Write::write_fmt(&mut out, format_args!("%{byte:02X}"));
        }
    }
    out
}

#[async_trait]
impl Source for Lezhincomics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filters())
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
            && let PrefValue::Bool(enabled) = value
            && let Ok(mut guard) = self.show_locked.lock()
        {
            *guard = enabled;
        }
        Ok(self.preferences_list())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.ranking(page, "daily", ALL_GENRE).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let week_day = Self::week_day((self.now)());
        self.serialization(week_day).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            let kind = filters::search_type(changes, 1);
            return self.search(page, query.trim(), &kind).await;
        }
        match filters::list_choice(changes) {
            ListChoice::WeekDay(week_day) => self.serialization(week_day).await,
            ListChoice::Ranking(kind) => self.ranking(page, kind, ALL_GENRE).await,
        }
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut updated = if fetch_details {
            self.details(&manga).await?
        } else {
            manga.clone()
        };
        updated.initialized = true;
        let chapters = if fetch_chapters {
            self.chapters(&manga).await?
        } else {
            chapters
        };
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
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let urls = self.viewer(&chapter.url).await?;
        Ok(urls
            .iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{url}#{}", chapter.url)),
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
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
    fn encodes_path_segments_like_the_original() {
        assert_eq!(encode_path_segment("ImmortalDays"), "ImmortalDays");
        assert_eq!(encode_path_segment("/zzzz-missing"), "%2Fzzzz-missing");
        assert_eq!(
            encode_path("ImmortalDays/chapter/01kt"),
            "ImmortalDays/chapter/01kt"
        );
    }

    #[test]
    fn builds_manga_and_chapter_urls() {
        let manga = SManga {
            url: "/zzzz-missing".to_owned(),
            ..SManga::default()
        };
        assert_eq!(
            Lezhincomics::manga_url(&manga),
            "https://lezhin.jp/comic/%2Fzzzz-missing"
        );
        let chapter = SChapter {
            url: "ImmortalDays/chapter/01kt".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            Lezhincomics::chapter_url(&chapter),
            "https://lezhin.jp/comic/ImmortalDays/chapter/01kt/viewer"
        );
    }

    #[test]
    fn resolves_the_week_day_in_tokyo_time() {
        assert_eq!(Lezhincomics::week_day(1_796_587_584_417), "mon");
        assert_eq!(Lezhincomics::week_day(1_796_673_984_417), "tue");
    }
}
