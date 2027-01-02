mod date;
mod dto;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;

use crate::dto::{
    AtHomeResponse, ChapterDto, ChapterListResponse, MangaDetailResponse, MangaListResponse,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://api.tulinh.workers.dev";
const SOURCE_ID: i64 = 5_308_336_236_041_321_626;
const API_TOKEN: &str = "tl_live_74b68abdc9db00654620cc3e0f0e2414667b0308a09bfc05";
const USER_AGENT: &str = "MangaVaultExtension (Android; OkHttp)";
const PAGE_LIMIT: i32 = 20;
const PREF_IMAGE_QUALITY: &str = "mangavault_image_quality";
const DEFAULT_IMAGE_QUALITY: &str = "s0";
const PREF_USER_TOKEN: &str = "mangavault_user_token";

const QUALITY_LABELS: [(&str, &str); 4] = [
    ("Gốc WebP (Khuyên dùng - Nhanh & Nhẹ)", "s0-rw"),
    ("Gốc nguyên bản (Original PNG/JPG)", "s0"),
    ("Tiết kiệm dữ liệu (1600px WebP)", "s1600-rw"),
    ("Tiết kiệm dữ liệu (1200px WebP)", "s1200-rw"),
];
const SORT_LABELS: [(&str, &str); 4] = [
    ("Lượt xem nhiều nhất (Top View)", "view_count"),
    ("Chương mới cập nhật", "latestUploadedChapter"),
    ("Mới đăng gần đây", "createdAt"),
    ("Tên truyện (A-Z)", "title"),
];
const STATUSES: [(&str, &str); 4] = [
    ("Đang tiến hành", "ongoing"),
    ("Đã hoàn thành", "completed"),
    ("Tạm ngưng", "hiatus"),
    ("Đã hủy", "cancelled"),
];
const LANGUAGES: [(&str, &str); 4] = [
    ("Manga (Nhật Bản)", "ja"),
    ("Manhwa (Hàn Quốc)", "ko"),
    ("Manhua (Trung Quốc)", "zh"),
    ("Truyện tranh Việt", "vi"),
];

struct Settings {
    image_quality: String,
    user_token: String,
}

pub struct Tulinhtruyen {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    settings: Mutex<Settings>,
}

impl Tulinhtruyen {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "TuLinhTruyen".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("TuLinhTruyen ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            settings: Mutex::new(Settings {
                image_quality: DEFAULT_IMAGE_QUALITY.to_owned(),
                user_token: String::new(),
            }),
        }
    }

    fn image_quality(&self) -> String {
        self.settings.lock().map_or_else(
            |_| DEFAULT_IMAGE_QUALITY.to_owned(),
            |settings| settings.image_quality.clone(),
        )
    }

    fn manga_token(&self) -> String {
        self.settings.lock().map_or_else(
            |_| API_TOKEN.to_owned(),
            |settings| {
                let current = settings.user_token.trim();
                if current.is_empty() {
                    API_TOKEN.to_owned()
                } else {
                    current.to_owned()
                }
            },
        )
    }

    fn request(&self, url: String) -> Request {
        Request::get(url)
            .header("X-Manga-Token", self.manga_token())
            .header("User-Agent", USER_AGENT)
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self.net.send(self.request(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }

    async fn manga_list_page(&self, url: String) -> Result<MangasPage, SourceError> {
        let response: MangaListResponse = self.get_json(url).await?;
        let mangas: Vec<SManga> = response
            .data
            .iter()
            .map(|manga| manga.to_smanga(BASE_URL))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: response.offset + response.limit < response.total,
        })
    }

    fn manga_list_url(page: i32, order: Option<(&str, &str)>) -> String {
        let offset = (page - 1).saturating_mul(PAGE_LIMIT);
        let mut url =
            format!("{BASE_URL}/manga?limit={PAGE_LIMIT}&offset={offset}&includes%5B%5D=cover_art");
        if let Some((key, direction)) = order {
            let _formatted = write!(url, "&order%5B{}%5D={direction}", encode(key));
        }
        url
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let (quality, token) = self.settings.lock().map_or_else(
            |_| (DEFAULT_IMAGE_QUALITY.to_owned(), String::new()),
            |settings| (settings.image_quality.clone(), settings.user_token.clone()),
        );
        vec![
            Preference::ListPreference {
                key: Some(PREF_IMAGE_QUALITY.to_owned()),
                title: Some("Chất lượng ảnh chương".to_owned()),
                summary: Some("%s".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(quality),
                default: Some(DEFAULT_IMAGE_QUALITY.to_owned()),
                entries: QUALITY_LABELS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                entry_values: QUALITY_LABELS
                    .iter()
                    .map(|(_, value)| (*value).to_owned())
                    .collect(),
            },
            Preference::EditTextPreference {
                key: Some(PREF_USER_TOKEN.to_owned()),
                title: Some("Token cá nhân (tùy chọn)".to_owned()),
                summary: Some("Để trống để dùng token chung của extension".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(token),
                default: Some(String::new()),
                dialog_title: None,
                dialog_message: None,
                text: None,
            },
        ]
    }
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
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn checkbox_group(name: &str, options: &[(&'static str, &'static str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

fn checked_values(
    changes: &[FilterChange],
    position: i32,
    options: &[(&'static str, &'static str)],
) -> Vec<String> {
    let mut selected = vec![false; options.len()];
    for change in changes.iter().filter(|change| change.position == position) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(value) = inner.check_box_state
            && let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = selected.get_mut(index)
        {
            *slot = value;
        }
    }
    options
        .iter()
        .zip(selected)
        .filter(|(_, checked)| *checked)
        .map(|((_, value), _)| (*value).to_owned())
        .collect()
}

fn sort_selection(changes: &[FilterChange]) -> SortSelection {
    changes
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.sort_state)
        .unwrap_or(SortSelection {
            index: 0,
            ascending: false,
        })
}

fn sort_order(selection: SortSelection) -> (String, &'static str) {
    let key = usize::try_from(selection.index)
        .ok()
        .and_then(|index| SORT_LABELS.get(index))
        .map_or("view_count", |(_, key)| *key);
    (
        key.to_owned(),
        if selection.ascending { "asc" } else { "desc" },
    )
}

fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Sort {
            name: "Sắp xếp theo".to_owned(),
            values: SORT_LABELS
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: Some(SortSelection {
                index: 0,
                ascending: false,
            }),
        },
        Filter::Separator {
            name: String::new(),
        },
        checkbox_group("Trạng thái", &STATUSES),
        Filter::Separator {
            name: String::new(),
        },
        checkbox_group("Xuất xứ", &LANGUAGES),
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        },
    ]
}

#[async_trait]
impl Source for Tulinhtruyen {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let (0 | 1, PrefValue::Text(text)) = (position, value)
            && let Ok(mut settings) = self.settings.lock()
        {
            if position == 0 {
                settings.image_quality = text;
            } else {
                settings.user_token = text;
            }
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list_page(Self::manga_list_url(page, Some(("view_count", "desc"))))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list_page(Self::manga_list_url(
            page,
            Some(("latestUploadedChapter", "desc")),
        ))
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Self::manga_list_url(page, None);
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            let _formatted = write!(url, "&title={}", encode(trimmed));
        }
        let selection = sort_selection(changes);
        let is_default = selection.index == 0 && !selection.ascending;
        if !is_default {
            let (key, direction) = sort_order(selection);
            let _formatted = write!(url, "&order%5B{}%5D={direction}", encode(&key));
        } else if !trimmed.is_empty() {
            url.push_str("&order%5Brelevance%5D=desc");
        } else {
            url.push_str("&order%5Bview_count%5D=desc");
        }
        for status in checked_values(changes, 2, &STATUSES) {
            let _formatted = write!(url, "&status%5B%5D={}", encode(&status));
        }
        for language in checked_values(changes, 4, &LANGUAGES) {
            let _formatted = write!(url, "&originalLanguage%5B%5D={}", encode(&language));
        }
        self.manga_list_page(url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_id = manga.url.rsplit('/').next().unwrap_or_default().to_owned();
        let mut details = manga.clone();
        if fetch_details {
            let url = format!(
                "{BASE_URL}/manga/{manga_id}?includes%5B%5D=cover_art&includes%5B%5D=author"
            );
            let response: MangaDetailResponse = self.get_json(url).await?;
            details = response.data.to_detailed_smanga(BASE_URL, &manga.url);
        }
        if fetch_details {
            details.initialized = true;
        }
        let chapters = if fetch_chapters {
            let url = format!("{BASE_URL}/manga/{manga_id}/feed?limit=500&order%5Bchapter%5D=desc");
            let response: ChapterListResponse = self.get_json(url).await?;
            response.data.iter().map(ChapterDto::to_schapter).collect()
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
        let manga_url = manga.map(|manga| {
            format!(
                "{BASE_URL}/manga/{}?view=web",
                manga.url.rsplit('/').next().unwrap_or_default()
            )
        });
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                Some(format!(
                    "{BASE_URL}/chapter/{}?view=web",
                    chapter.url.rsplit('/').next().unwrap_or_default()
                ))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_id = chapter.url.rsplit('/').next().unwrap_or_default();
        let response: AtHomeResponse = self
            .get_json(format!("{BASE_URL}/at-home/server/{chapter_id}"))
            .await?;
        let base = response
            .base_url
            .unwrap_or_else(|| format!("{BASE_URL}/media"));
        let quality = self.image_quality();
        Ok(response
            .chapter
            .data
            .iter()
            .enumerate()
            .map(|(index, file)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!(
                    "{base}/{quality}/{}/{}",
                    response.chapter.hash, file
                )),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_query_values_like_okhttp() {
        assert_eq!(encode("view_count"), "view_count");
        assert_eq!(encode("a b"), "a%20b");
        assert_eq!(encode("Sắp xếp"), "S%E1%BA%AFp%20x%E1%BA%BFp");
    }

    #[test]
    fn sort_orders_follow_the_selection() {
        assert_eq!(
            sort_order(SortSelection {
                index: 1,
                ascending: false
            }),
            ("latestUploadedChapter".to_owned(), "desc")
        );
        assert_eq!(
            sort_order(SortSelection {
                index: 3,
                ascending: true
            }),
            ("title".to_owned(), "asc")
        );
        assert_eq!(
            sort_order(SortSelection {
                index: 9,
                ascending: false
            }),
            ("view_count".to_owned(), "desc")
        );
    }

    #[test]
    fn reads_checked_group_values() {
        let changes = [
            FilterChange {
                position: 2,
                group_change: Some(Box::new(FilterChange {
                    position: 0,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
            FilterChange {
                position: 2,
                group_change: Some(Box::new(FilterChange {
                    position: 2,
                    check_box_state: Some(true),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
        ];
        assert_eq!(
            checked_values(&changes, 2, &STATUSES),
            vec!["ongoing".to_owned(), "hiatus".to_owned()]
        );
    }
}
