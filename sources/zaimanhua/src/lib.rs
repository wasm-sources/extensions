#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod filters;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;

use crate::dto::{ChapterDataDto, ChapterImagesDto, MangaDto, PageDto, ResponseDto, Wrapped};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manhua.zaimanhua.com";
const MOBILE_BASE_URL: &str = "https://m.zaimanhua.com";
const API_URL: &str = "https://v4api.zaimanhua.com/app/v1";
const PC_API_URL: &str = "https://manhua.zaimanhua.com/api/v1/comic2";
const USERNAME_PREF: &str = "USERNAME";
const PASSWORD_PREF: &str = "PASSWORD";
const TOKEN_PREF: &str = "TOKEN";
const COMMENTS_PREF: &str = "COMMENTS";
const COMMENTS_FLAG: &str = "COMMENTS";

pub struct Zaimanhua {
    info: SourceInfo,
    net: Net,
    now: Clock,
    preferences: Mutex<Preferences>,
}

#[derive(Default)]
struct Preferences {
    comments: bool,
    username: String,
    password: String,
    token: String,
}

impl Zaimanhua {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 524_579_092_615_598_717,
                name: "再漫画".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("再漫画 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            preferences: Mutex::new(Preferences::default()),
        }
    }

    fn comments_enabled(&self) -> bool {
        self.preferences.lock().is_ok_and(|guard| guard.comments)
    }

    fn token(&self) -> String {
        self.preferences
            .lock()
            .map_or_else(|_| String::new(), |guard| guard.token.clone())
    }

    fn with_auth(&self, request: Request) -> Request {
        let token = self.token();
        if token.is_empty() {
            request
        } else {
            request.header("authorization", format!("Bearer {token}"))
        }
    }

    fn detail_url(id: &str) -> String {
        format!("{API_URL}/comic/detail/{id}?_v=2.2.5")
    }

    async fn envelope_data<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self
            .net
            .send(self.with_auth(Request::get(url)))
            .await?
            .success()?;
        let parsed: ResponseDto<Wrapped<T>> = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        if !parsed.errmsg.is_empty() {
            return Err(SourceError::Other(parsed.errmsg));
        }
        parsed
            .data
            .data
            .ok_or_else(|| SourceError::Other("missing data".to_owned()))
    }

    async fn fetch_manga_details(&self, id: &str) -> Result<SManga, SourceError> {
        let manga: MangaDto = self.envelope_data(Self::detail_url(id)).await?;
        Ok(manga.to_smanga())
    }

    async fn fetch_chapter_list(&self, manga_id: &str) -> Result<Vec<SChapter>, SourceError> {
        let mut data: ChapterDataDto = self.envelope_data(Self::detail_url(manga_id)).await?;
        if data.should_refetch() {
            data = self
                .envelope_data(format!("{PC_API_URL}/comic/detail?id={manga_id}"))
                .await?;
        }
        data.parse_chapter_list((self.now)())
    }

    async fn parse_manga_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let response = self
            .net
            .send(self.with_auth(Request::get(url)))
            .await?
            .success()?;
        let parsed: ResponseDto<Option<Vec<dto::PageItemDto>>> =
            serde_json::from_str(&response.text())
                .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        let mangas = parsed
            .data
            .filter(|mangas| !mangas.is_empty())
            .ok_or_else(|| SourceError::Other("没有更多结果了".to_owned()))?;
        Ok(MangasPage {
            mangas: mangas.iter().map(dto::PageItemDto::to_smanga).collect(),
            has_next_page: true,
        })
    }
}

fn select_state(changes: &[FilterChange], position: i32, inner: Option<i32>) -> usize {
    changes
        .iter()
        .filter(|change| change.position == position)
        .find_map(|change| match inner {
            Some(inner) => change
                .group_change
                .as_deref()
                .filter(|child| child.position == inner)
                .and_then(|child| child.select_state),
            None => change.select_state,
        })
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

fn encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        let ch = char::from(byte);
        if ch.is_ascii_alphanumeric() || "-._~".contains(ch) {
            out.push(ch);
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn add_query(url: &mut String, key: &str, values: &[(&'static str, &'static str)], index: usize) {
    let value = filters::value_at(values, index);
    if !value.is_empty() {
        let _formatted = write!(url, "&{key}={value}");
    }
}

#[async_trait]
impl Source for Zaimanhua {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filter_list())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let (comments, username, password, token) = self.preferences.lock().map_or_else(
            |_| (false, String::new(), String::new(), String::new()),
            |guard| {
                (
                    guard.comments,
                    guard.username.clone(),
                    guard.password.clone(),
                    guard.token.clone(),
                )
            },
        );
        let login = if token.is_empty() {
            "未登录"
        } else {
            "已登录"
        };
        let credentials_summary =
            "该配置被修改后，会清空令牌(Token)以便重新登录；如果登录失败，会清空该配置";
        Ok(vec![
            Preference::SwitchPreference {
                key: Some(COMMENTS_PREF.to_owned()),
                title: Some("章末吐槽页".to_owned()),
                summary: Some("修改后，已加载的章节需要清除章节缓存才能生效。".to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(comments),
                default: false,
            },
            Preference::EditTextPreference {
                key: Some(USERNAME_PREF.to_owned()),
                title: Some("用户名".to_owned()),
                summary: Some(credentials_summary.to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(username).filter(|value| !value.is_empty()),
                default: None,
                dialog_title: None,
                dialog_message: None,
                text: None,
            },
            Preference::EditTextPreference {
                key: Some(PASSWORD_PREF.to_owned()),
                title: Some("密码".to_owned()),
                summary: Some(credentials_summary.to_owned()),
                visible: true,
                enabled: true,
                current_value: Some(password).filter(|value| !value.is_empty()),
                default: None,
                dialog_title: None,
                dialog_message: None,
                text: None,
            },
            Preference::EditTextPreference {
                key: Some(TOKEN_PREF.to_owned()),
                title: Some("令牌(Token)".to_owned()),
                summary: Some(format!(
                    "当前登录状态：{login}\n填写用户名和密码后，不会立刻尝试登录，会在下次请求时自动尝试"
                )),
                visible: true,
                enabled: false,
                current_value: Some(token).filter(|value| !value.is_empty()),
                default: None,
                dialog_title: None,
                dialog_message: None,
                text: None,
            },
        ])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let Ok(mut guard) = self.preferences.lock() {
            match (position, value) {
                (0, PrefValue::Bool(value)) => guard.comments = value,
                (1, PrefValue::Text(value)) => {
                    guard.username = value;
                    guard.token.clear();
                }
                (2, PrefValue::Text(value)) => {
                    guard.password = value;
                    guard.token.clear();
                }
                _ => {}
            }
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.parse_manga_list(format!("{API_URL}/comic/rank/list?tag_id=0&page={page}"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.parse_manga_list(format!("{API_URL}/comic/update/list/0/{page}"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let time = select_state(filters, 1, Some(0));
        let search_by_id = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.check_box_state)
            .unwrap_or(false);
        if query.is_empty() && time != 0 {
            let mut url = format!("{API_URL}/comic/rank/list?tag_id=0");
            add_query(&mut url, "by_time", filters::TIMES, time);
            add_query(
                &mut url,
                "rank_type",
                filters::RANK_TYPES,
                select_state(filters, 1, Some(1)),
            );
            let _formatted = write!(url, "&page={page}");
            return self.parse_manga_list(url).await;
        }
        if query.is_empty() {
            let mut url = format!(
                "{API_URL}/comic/filter/list?size={}",
                dto::DEFAULT_PAGE_SIZE
            );
            add_query(
                &mut url,
                "sortType",
                filters::SORT_TYPES,
                select_state(filters, 4, Some(0)),
            );
            add_query(
                &mut url,
                "status",
                filters::STATUSES,
                select_state(filters, 4, Some(1)),
            );
            add_query(
                &mut url,
                "cate",
                filters::CATES,
                select_state(filters, 4, Some(2)),
            );
            add_query(
                &mut url,
                "zone",
                filters::ZONES,
                select_state(filters, 4, Some(3)),
            );
            add_query(
                &mut url,
                "theme",
                filters::THEMES,
                select_state(filters, 4, Some(4)),
            );
            let _formatted = write!(url, "&page={page}");
            let response = self
                .net
                .send(self.with_auth(Request::get(url)))
                .await?
                .success()?;
            let parsed: ResponseDto<PageDto> = serde_json::from_str(&response.text())
                .map_err(|error| SourceError::Other(format!("json: {error}")))?;
            return parsed.data.to_mangas_page(page);
        }
        if search_by_id && query.parse::<i32>().is_ok_and(|id| id > 0) {
            return Ok(MangasPage {
                mangas: vec![self.fetch_manga_details(query).await?],
                has_next_page: false,
            });
        }
        let url = format!(
            "{API_URL}/search/index?source=0&size={}&keyword={}&page={page}",
            dto::DEFAULT_PAGE_SIZE,
            encode(query)
        );
        let response = self
            .net
            .send(self.with_auth(Request::get(url)))
            .await?
            .success()?;
        let parsed: ResponseDto<PageDto> = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        parsed.data.to_mangas_page(page)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        details: bool,
        chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let updated_manga = if details {
            self.fetch_manga_details(&manga.url).await?
        } else {
            manga
        };
        let updated_chapters = if chapters_requested {
            self.fetch_chapter_list(&updated_manga.url).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url =
            manga.map(|manga| format!("{MOBILE_BASE_URL}/pages/comic/detail?id={}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                let (manga_id, chapter_id) = chapter
                    .url
                    .split_once('/')
                    .map_or((chapter.url.as_str(), ""), |(manga, chapter)| {
                        (manga, chapter)
                    });
                Ok(Some(format!(
                    "{MOBILE_BASE_URL}/pages/comic/page?comic_id={manga_id}&chapter_id={chapter_id}"
                )))
            })
            .collect::<Result<Vec<_>, SourceError>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let data: ChapterImagesDto = self
            .envelope_data(format!("{API_URL}/comic/chapter/{}?_v=2.2.5", chapter.url))
            .await?;
        if !data.can_read {
            return Err(SourceError::Other(
                "用户权限不足，请提升用户等级".to_owned(),
            ));
        }
        let mut pages: Vec<Page> = data
            .images
            .iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!(
                    "{image}#{{\"url\":\"{}\",\"index\":{index}}}",
                    chapter.url
                )),
                music_key: None,
            })
            .collect();
        if self.comments_enabled() {
            let (manga_id, chapter_id) = chapter
                .url
                .split_once('/')
                .map_or((chapter.url.as_str(), ""), |(manga, chapter)| {
                    (manga, chapter)
                });
            pages.push(Page {
                index: i32::try_from(pages.len()).unwrap_or(i32::MAX),
                url: COMMENTS_FLAG.to_owned(),
                image_url: Some(format!(
                    "{API_URL}/viewpoint/list?comicId={manga_id}&chapterId={chapter_id}"
                )),
                music_key: None,
            });
        }
        Ok(pages)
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
        let raw = self.image_url(page).await?;
        let url: String = raw.split('#').next().unwrap_or(&raw).to_owned();
        let request = if page.url == COMMENTS_FLAG {
            self.with_auth(Request::get(url))
        } else {
            Request::get(url)
        };
        let fetched = self.net.send(request).await?.success()?.into_fetched();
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
    fn group_states_default_to_the_first_option() {
        assert_eq!(select_state(&[], 1, Some(0)), 0);
        let change = FilterChange {
            position: 4,
            group_change: Some(Box::new(FilterChange {
                position: 2,
                select_state: Some(3),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        assert_eq!(select_state(&[change], 4, Some(2)), 3);
    }

    #[test]
    fn query_helpers_skip_empty_values() {
        let mut url = String::from("x");
        add_query(&mut url, "by_time", filters::TIMES, 0);
        assert_eq!(url, "x");
        add_query(&mut url, "by_time", filters::TIMES, 2);
        assert_eq!(url, "x&by_time=1");
    }
}
