mod parse;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Mutex;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

const SOURCE_ID: i64 = 4_675_071_651_088_970_593;
const SOURCE_NAME: &str = "코믹툰툰 (unoriginal)";
const SOURCE_LANG: &str = "ko";
const DEFAULT_BASE_URL: &str = "https://comictt12.com";
const PREF_OVERRIDE_BASE_URL: &str = "overrideBaseUrl";

const SORT_OPTIONS: &[(&str, &str)] = &[("최신순", ""), ("인기순", "hits"), ("신작순", "ctime")];
const STATUS_OPTIONS: &[(&str, &str)] = &[("연재", ""), ("완결", "2")];
const GENRE_OPTIONS: &[(&str, &str)] = &[
    ("전체", ""),
    ("성인", "6"),
    ("드라마", "7"),
    ("판타지", "8"),
    ("액션", "9"),
    ("로맨스", "10"),
    ("일상", "11"),
    ("개그", "12"),
    ("미스터리", "13"),
    ("순정", "14"),
    ("스포츠", "15"),
    ("BL", "16"),
    ("스릴러", "17"),
    ("무협", "18"),
    ("학원", "19"),
    ("공포", "20"),
    ("스토리", "21"),
];
const DAY_OPTIONS: &[(&str, &str)] = &[
    ("전체", ""),
    ("월", "54"),
    ("화", "55"),
    ("수", "56"),
    ("목", "57"),
    ("금", "58"),
    ("토일", "5960"),
];

pub struct Comictt {
    info: SourceInfo,
    net: Net,
    base_url: Mutex<String>,
}

#[must_use]
pub fn create(net: Net) -> Comictt {
    Comictt {
        info: SourceInfo {
            id: SOURCE_ID,
            name: SOURCE_NAME.to_owned(),
            lang: SOURCE_LANG.to_owned(),
            supports_latest: true,
            is_configurable: true,
            display_name: format!("{SOURCE_NAME} ({})", SOURCE_LANG.to_ascii_uppercase()),
            base_url: Some(DEFAULT_BASE_URL.to_owned()),
            home_url: Some(DEFAULT_BASE_URL.to_owned()),
        },
        net,
        base_url: Mutex::new(DEFAULT_BASE_URL.to_owned()),
    }
}

impl Comictt {
    fn base(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| DEFAULT_BASE_URL.to_owned(), |guard| guard.clone())
    }

    fn base_parsed(&self) -> Result<Url, SourceError> {
        let raw = self.base();
        Url::parse(&raw)
            .map_err(|error| SourceError::Other(format!("invalid base url {raw}: {error}")))
    }

    fn page_url(&self, page: &str, id: &str) -> Result<String, SourceError> {
        let mut url = self.base_parsed()?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?
            .push(page);
        url.query_pairs_mut().append_pair("id", id);
        Ok(url.into())
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let final_url = if response.url.is_empty() {
            url.to_owned()
        } else {
            response.url.clone()
        };
        let body = response.text();
        let document = Html::parse_document(&body);
        let base = parse::document_base(&document, &final_url)?;
        Ok((document, base))
    }

    async fn fetch_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_document(url).await?;
        let mangas = parse::parse_manga_list(&document, &base)?;
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    fn select_value(options: &[(&str, &'static str)], index: usize) -> &'static str {
        options.get(index).map_or("", |entry| entry.1)
    }

    fn host_without_digits(url: &Url) -> Option<String> {
        url.host_str()
            .map(|host| host.chars().filter(|ch| !ch.is_ascii_digit()).collect())
    }
}

#[async_trait]
impl Source for Comictt {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "검색어 입력 시 필터는 무시됩니다".to_owned(),
            },
            Filter::Select {
                name: "정렬".to_owned(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 1,
            },
            Filter::Select {
                name: "상태".to_owned(),
                values: STATUS_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "장르".to_owned(),
                values: GENRE_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "요일".to_owned(),
                values: DAY_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let current = self.base();
        Ok(vec![Preference::EditTextPreference {
            key: Some(PREF_OVERRIDE_BASE_URL.to_owned()),
            title: Some("Custom Base URL".to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(DEFAULT_BASE_URL.to_owned()),
            dialog_title: Some("Custom Base URL".to_owned()),
            dialog_message: Some("Leave blank to use the default URL.".to_owned()),
            text: None,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let (0, PrefValue::Text(text)) = (position, value) {
            let trimmed = text.trim();
            let next = if trimmed.is_empty() {
                Some(DEFAULT_BASE_URL.to_owned())
            } else {
                Url::parse(trimmed)
                    .ok()
                    .filter(|u| matches!(u.scheme(), "http" | "https"))
                    .map(|u| u.as_str().trim_end_matches('/').to_owned())
            };
            if let Some(next_base) = next
                && let Ok(mut guard) = self.base_url.lock()
            {
                *guard = next_base;
            }
        }
        self.preferences().await
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mut url = self.base_parsed()?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?
            .push("mlist.php");
        url.query_pairs_mut().append_pair("odtype", "hits");
        self.fetch_list(url.as_str()).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mut url = self.base_parsed()?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?
            .push("mlist.php");
        self.fetch_list(url.as_str()).await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let trimmed = query.trim();
        let mut url = self.base_parsed()?;
        if !trimmed.is_empty() {
            url.path_segments_mut()
                .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?
                .push("search.php");
            url.query_pairs_mut().append_pair("keyword", trimmed);
            return self.fetch_list(url.as_str()).await;
        }
        let mut sort_idx: usize = 1;
        let mut status_idx: usize = 0;
        let mut genre_idx: usize = 0;
        let mut day_idx: usize = 0;
        for change in filters {
            if let Some(state) = change.select_state
                && let Ok(idx) = usize::try_from(state)
            {
                match change.position {
                    1 => sort_idx = idx,
                    2 => status_idx = idx,
                    3 => genre_idx = idx,
                    4 => day_idx = idx,
                    _ => {}
                }
            }
        }
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?
            .push("mlist.php");
        url.query_pairs_mut()
            .append_pair("odtype", Self::select_value(SORT_OPTIONS, sort_idx))
            .append_pair("sl", Self::select_value(STATUS_OPTIONS, status_idx))
            .append_pair("type1", Self::select_value(GENRE_OPTIONS, genre_idx))
            .append_pair("type2", Self::select_value(DAY_OPTIONS, day_idx));
        self.fetch_list(url.as_str()).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Ok(MangaUpdate {
                manga,
                chapters,
                related: None,
            });
        }
        let url = self.page_url("mview1.php", &manga.url)?;
        let (document, base) = self.get_document(&url).await?;
        let updated_manga = if fetch_details {
            parse::parse_details(&manga, &document, &base)?
        } else {
            manga
        };
        let updated_chapters = if fetch_chapters {
            parse::parse_chapters(&document, &base)?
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
        let manga_url = match manga {
            Some(entry) => Some(self.page_url("mview1.php", &entry.url)?),
            None => None,
        };
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            chapter_urls.push(Some(self.page_url("mview2.php", &chapter.url)?));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = self.page_url("mview2.php", &chapter.url)?;
        let (document, base) = self.get_document(&url).await?;
        parse::parse_pages(&document, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_thumbnail(&url).await?;
        if let Some(tx) = progress {
            let _sent = tx.send(100).await;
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

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Ok(false);
        };
        let Ok(base) = self.base_parsed() else {
            return Ok(false);
        };
        Ok(Self::host_without_digits(&parsed) == Self::host_without_digits(&base))
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let parsed = Url::parse(url).ok().ok_or(SourceError::NotFound)?;
        let base = self.base_parsed().ok().ok_or(SourceError::NotFound)?;
        if Self::host_without_digits(&parsed) != Self::host_without_digits(&base) {
            return Err(SourceError::NotFound);
        }
        let id = parsed
            .query_pairs()
            .find_map(|(k, v)| (k == "id").then(|| v.into_owned()))
            .ok_or(SourceError::NotFound)?;
        let last_segment = parsed
            .path_segments()
            .and_then(Iterator::last)
            .ok_or(SourceError::NotFound)?;
        let series_id = match last_segment {
            "mview1.php" => id,
            "mview2.php" => {
                let chapter_url = self.page_url("mview2.php", &id)?;
                let (document, _) = self.get_document(&chapter_url).await?;
                parse::extract_series_id_from_chapter(&document)?
            }
            _ => return Err(SourceError::NotFound),
        };
        let seed = SManga {
            url: series_id,
            ..SManga::default()
        };
        let updated = self.manga_update(seed, Vec::new(), true, false).await?;
        if updated.manga.title.as_deref().unwrap_or("").is_empty() {
            return Err(SourceError::NotFound);
        }
        Ok(ResolvedResource::Manga {
            manga: updated.manga,
            chapter: None,
        })
    }
}
