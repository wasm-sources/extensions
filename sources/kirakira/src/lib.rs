mod date;
mod dto;
mod settings;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::{format_unlock_date, parse_instant};
use crate::dto::{
    ApiErrorDto, ChapterPagesDto, ComicDetailsDto, ComicListDto, PageImageDto, non_blank,
};
use crate::settings::Settings;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://truyenkira.net";
const SOURCE_ID: i64 = 6_706_783_596_626_868_301;
const AUTO_UNLOCK_KEY: &str = "autoUnlockChapters";
const LOCKED_CHAPTER_MESSAGE: &str =
    "Vui lòng đăng nhập bằng tài khoản phù hợp qua webview để xem chương này";
const SORT_OPTIONS: [(&str, Option<&str>); 3] = [
    ("Mới cập nhật", None),
    ("Lượt xem", Some("views")),
    ("Mới thêm", Some("new")),
];
const STATUS_OPTIONS: [(&str, Option<&str>); 3] = [
    ("Tất cả", None),
    ("Đang ra", Some("updating")),
    ("Hoàn thành", Some("completed")),
];

pub struct Kirakira {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    settings: Settings,
    auto_unlock: AtomicBool,
}

impl Kirakira {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "KiraKira".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("KiraKira ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            settings: Settings::new(BASE_URL),
            auto_unlock: AtomicBool::new(false),
        }
    }

    fn is_auto_unlock(&self) -> bool {
        self.auto_unlock.load(Ordering::Relaxed)
    }

    fn host(&self) -> String {
        Url::parse(&self.settings.base_url())
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_else(|| "truyenkira.net".to_owned())
    }

    fn api_url(&self) -> String {
        format!("https://api.{}", self.host())
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(api_request(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn genre_manga_list(
        &self,
        page: i32,
        sort: Option<&str>,
        status: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let mut url = format!("{}/genres/all?type=all&page={page}", self.api_url());
        if let Some(sort) = sort {
            url.push_str("&sort=");
            url.push_str(sort);
        }
        if let Some(status) = status {
            url.push_str("&status=");
            url.push_str(status);
        }
        let list: ComicListDto = self.get_json(&url).await?;
        Ok(list.to_mangas_page())
    }

    fn chapter_name(&self, chapter: &crate::dto::ChapterDto) -> Option<String> {
        let title = chapter.name.clone()?;
        let locked = chapter.coin_price.unwrap_or(0) > 0;
        if !locked || self.is_auto_unlock() {
            return Some(title);
        }
        let unlock = chapter.unlock_at.as_deref().and_then(format_unlock_date);
        let mut name = String::from("🔒 ");
        name.push_str(&title);
        if let Some(unlock) = unlock {
            name.push_str(" [Mở khóa: ");
            name.push_str(&unlock);
            name.push(']');
        }
        Some(name)
    }
}

fn api_request(url: &str) -> Request {
    Request::get(url.to_owned())
        .header("Accept", "application/json")
        .header("X-Requested-With", "XMLHttpRequest")
}

fn parse_status(status: Option<&str>) -> i32 {
    match status {
        Some(text) if text.eq_ignore_ascii_case("updating") => 1,
        Some(text) if text.eq_ignore_ascii_case("ongoing") => 1,
        Some(text) if text.eq_ignore_ascii_case("completed") => 2,
        _ => 0,
    }
}

#[must_use]
pub fn extract_comic_slug(url: &str) -> Option<String> {
    let pattern = Regex::new(r"/comics/([^/?#]+)").ok()?;
    if let Some(captures) = pattern.captures(url) {
        return captures.get(1).map(|group| group.as_str().to_owned());
    }
    let before = url.split('/').next().unwrap_or_default();
    Some(before.to_owned()).filter(|slug| !slug.is_empty())
}

#[must_use]
pub fn extract_chapter_info(url: &str) -> Option<(String, String)> {
    let pattern = Regex::new(r"(?:/chapters/)?([^/?#]+)/([^/?#]+)").ok()?;
    let captures = pattern.captures(url)?;
    let slug = captures.get(1)?.as_str().to_owned();
    let chapter = captures.get(2)?.as_str().to_owned();
    Some((slug, chapter))
}

#[async_trait]
impl Source for Kirakira {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sắp xếp".to_owned(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Trạng thái".to_owned(),
                values: STATUS_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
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
        let mut preferences = self.settings.preferences();
        preferences.push(Preference::SwitchPreference {
            key: Some(AUTO_UNLOCK_KEY.to_owned()),
            title: Some("Tự động mở khóa chương".to_owned()),
            summary: Some("Có thể gây chậm hoặc crash cân nhắc khi sử dụng.".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.is_auto_unlock()),
            default: false,
        });
        Ok(preferences)
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        match (position, value) {
            (0, value) => self.settings.set(0, value),
            (1, PrefValue::Bool(flag)) => self.auto_unlock.store(flag, Ordering::Relaxed),
            _ => {}
        }
        let mut preferences = self.settings.preferences();
        preferences.push(Preference::SwitchPreference {
            key: Some(AUTO_UNLOCK_KEY.to_owned()),
            title: Some("Tự động mở khóa chương".to_owned()),
            summary: Some("Có thể gây chậm hoặc crash cân nhắc khi sử dụng.".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.is_auto_unlock()),
            default: false,
        });
        Ok(preferences)
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.genre_manga_list(page, Some("views"), None).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.genre_manga_list(page, None, None).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            let url = format!("{}/search?q={}&page={page}", self.api_url(), encode(query));
            let list: ComicListDto = self.get_json(&url).await?;
            return Ok(list.to_mangas_page());
        }
        let sort = select_value(changes, 2, &SORT_OPTIONS);
        let status = select_value(changes, 3, &STATUS_OPTIONS);
        self.genre_manga_list(page, sort, status).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        previous: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = extract_comic_slug(&manga.url)
            .ok_or_else(|| SourceError::Other("Không tìm thấy mã truyện".to_owned()))?;
        let payload: ComicDetailsDto = self
            .get_json(&format!("{}/comics/{slug}", self.api_url()))
            .await?;
        let mut teams: Vec<_> = [
            payload.author.as_ref().and_then(|v| v.name.clone()),
            payload.uploader.as_ref().and_then(|v| v.full_name.clone()),
        ]
        .into_iter()
        .flatten()
        .filter(|s| !s.trim().is_empty())
        .collect();
        teams.dedup();
        let details = if fetch_details {
            comic_details(&payload, &slug, &teams)
        } else {
            manga
        };
        let mut chapters = Vec::new();
        for chapter in &payload.chapters {
            let Some(id) = chapter.id else { continue };
            let Some(name) = self.chapter_name(chapter) else {
                continue;
            };
            let locked = chapter.coin_price.unwrap_or(0) > 0;
            let mut url = format!("/chapters/{slug}/{id}");
            if locked && !self.is_auto_unlock() {
                url.push_str("?is_locked=1");
            }
            chapters.push(SChapter {
                url,
                name,
                scanlators: teams.clone(),
                content_access: if locked && !self.is_auto_unlock() {
                    chapter
                        .unlock_at
                        .as_deref()
                        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                        .map_or(ext_common::api::ContentAccess::Locked, |d| {
                            ext_common::api::ContentAccess::Scheduled {
                                unlock_at_ms: d.timestamp_millis(),
                            }
                        })
                } else {
                    ext_common::api::ContentAccess::Open
                },
                note: chapter
                    .unlock_at
                    .as_deref()
                    .filter(|_| locked && !self.is_auto_unlock())
                    .and_then(format_unlock_date)
                    .map(|s| format!("Mở khóa: {s}")),
                stats: ext_common::api::ChapterStats {
                    views: chapter.views,
                    likes: None,
                },
                chapter_number: -1.0,
                scanlator: None,
                date_upload: chapter
                    .unlock_at
                    .as_deref()
                    .map_or(0, |at| parse_instant(Some(at))),
                memo: Map::default(),
                ..Default::default()
            });
        }
        Ok(MangaUpdate {
            manga: details,
            chapters: if fetch_chapters { chapters } else { previous },
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.settings.base_url();
        let manga_url = manga.map(|manga| format!("{base}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = Url::parse(&format!("{}{}", self.settings.base_url(), chapter.url))
            .map_err(|error| SourceError::Other(format!("chapter url: {error}")))?;
        if chapter_url
            .query_pairs()
            .any(|(name, value)| name == "is_locked" && value == "1")
        {
            return Err(SourceError::Other(LOCKED_CHAPTER_MESSAGE.to_owned()));
        }
        let (slug, chapter_id) = extract_chapter_info(&chapter.url)
            .ok_or_else(|| SourceError::Other("Không tìm thấy thông tin chương".to_owned()))?;
        let url = format!("{}/comics/{slug}/chapters/{chapter_id}", self.api_url());
        let response = self.net.send(api_request(&url)).await?;
        if !(200..300).contains(&response.code) {
            if response.code == 401 && self.is_auto_unlock() {
                return Err(SourceError::Other(LOCKED_CHAPTER_MESSAGE.to_owned()));
            }
            let message = serde_json::from_slice::<ApiErrorDto>(&response.body)
                .ok()
                .and_then(|error| error.message);
            return Err(SourceError::Other(
                message.unwrap_or_else(|| "Không thể tải dữ liệu chương".to_owned()),
            ));
        }
        let payload: ChapterPagesDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("chapter pages: {error}")))?;
        let image_urls: Vec<String> = payload
            .images
            .iter()
            .filter_map(|image: &PageImageDto| non_blank(image.src.as_deref()))
            .collect();
        if image_urls.is_empty() {
            if payload.coin_price.unwrap_or(0) > 0 && payload.is_purchased == Some(false) {
                return Err(SourceError::Other(LOCKED_CHAPTER_MESSAGE.to_owned()));
            }
            return Err(SourceError::Other("Không tìm thấy hình ảnh".to_owned()));
        }
        Ok(image_urls
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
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
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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
            .send(Request::get(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }
}

fn select_value<'a>(
    changes: &[FilterChange],
    position: i32,
    options: &'a [(&'a str, Option<&'a str>)],
) -> Option<&'a str> {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|state| options.get(state))
        .and_then(|(_, value)| *value)
}

fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(char::from(byte)),
            b' ' => {
                let _formatted = write!(out, "%20");
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn comic_details(payload: &ComicDetailsDto, slug: &str, teams: &[String]) -> SManga {
    let genres: Vec<String> = payload
        .genres
        .iter()
        .filter_map(|g| g.name.clone())
        .collect();
    let genre = Some(genres.join(", ")).filter(|joined| !joined.is_empty());
    SManga {
        url: format!("/comics/{slug}"),
        title: Some(payload.title.clone()),
        thumbnail_url: non_blank(payload.thumbnail.as_deref())
            .or_else(|| non_blank(payload.banner_image_url.as_deref())),
        author: payload.authors.clone(),
        alt_titles: payload.other_names.clone(),
        banner: non_blank(payload.banner_image_url.as_deref()),
        original_language: payload
            .kind
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .or_else(|| {
                genres
                    .iter()
                    .find_map(|g| ext_common::metadata::comic_type_language(g))
            })
            .map(str::to_owned),
        genres,
        stats: ext_common::api::MangaStats {
            views: payload.total_views,
            followers: payload.followers.as_deref().and_then(parse_count),
            likes: None,
        },
        extra_info: (!teams.is_empty())
            .then(|| ext_common::api::ExtraInfo {
                label: "Nhóm dịch".to_owned(),
                value: teams.join(", "),
            })
            .into_iter()
            .collect(),
        description: payload.description.clone(),
        genre,
        status: parse_status(payload.status.as_deref()),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::default(),
        ..SManga::default()
    }
}

fn parse_count(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let raw = text.get(start..)?;
    let end = raw
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, ',' | '.'))
        .unwrap_or(raw.len());
    let digits = raw.get(..end)?;
    let scale = match raw
        .get(end..)?
        .trim_start()
        .chars()
        .next()
        .unwrap_or(' ')
        .to_ascii_lowercase()
    {
        'k' => 3,
        'm' => 6,
        'b' => 9,
        _ => 0,
    };
    if scale == 0 {
        return digits.replace([',', '.'], "").parse().ok();
    }
    let (whole, fraction) = digits.split_once([',', '.']).unwrap_or((digits, ""));
    let padded = format!("{fraction:0<scale$}");
    format!("{whole}{}", padded.get(..scale)?).parse().ok()
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_slugs_and_chapter_ids() {
        assert_eq!(
            extract_comic_slug("/comics/loi-to-tinh-manh-me").as_deref(),
            Some("loi-to-tinh-manh-me")
        );
        assert_eq!(
            extract_comic_slug("loi-to-tinh-manh-me").as_deref(),
            Some("loi-to-tinh-manh-me")
        );
        assert_eq!(
            extract_chapter_info("/chapters/loi-to-tinh-manh-me/66?is_locked=1"),
            Some(("loi-to-tinh-manh-me".to_owned(), "66".to_owned()))
        );
    }

    #[test]
    fn select_changes_are_read_from_the_genre_layout() {
        let changes = [FilterChange {
            position: 2,
            select_state: Some(1),
            ..FilterChange::default()
        }];
        assert_eq!(select_value(&changes, 2, &SORT_OPTIONS), Some("views"));
        let none = [FilterChange {
            position: 0,
            select_state: Some(2),
            ..FilterChange::default()
        }];
        assert_eq!(select_value(&none, 2, &SORT_OPTIONS), None);
    }

    #[test]
    fn maps_api_statuses() {
        assert_eq!(parse_status(Some("updating")), 1);
        assert_eq!(parse_status(Some("COMPLETED")), 2);
        assert_eq!(parse_status(None), 0);
    }
}
