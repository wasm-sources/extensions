mod dto;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    ChapterListDto, GenreDto, MangaDetailsDto, MangaListDto, PageListDto, to_app_host,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const DEFAULT_BASE_URL: &str = "https://meshmanga.com";
const API_URL: &str = "https://appswat.com/v2/api/v2/";
const SOURCE_ID: i64 = 7_657_007_209_499_352_344;
const SOURCE_NAME: &str = "MangaSwat";
const OVERRIDE_BASE_URL_PREF: &str = "overrideBaseUrl";
const CUSTOM_URL_TITLE: &str = "عنوان أساسي مخصص";
const CUSTOM_URL_MESSAGE: &str = "اترك الحقل فارغًا لاستخدام العنوان الافتراضي";
const FILTER_HINT: &str = "اضغط على 'إعادة تعيين' لتحميل الفلاتر";

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("المتابعين", "followers_count"),
    ("المشاهدات", "views_count"),
    ("التقييم", "rating"),
    ("عدد الفصول", "chapters_count"),
    ("تاريخ الإضافة", "created_at"),
    ("الاسم", "title"),
];
const TYPES: &[(&str, i32)] = &[
    ("مانهوا كوري", 131),
    ("مانها صيني", 132),
    ("مانجا ياباني", 133),
    ("ياباني ملون", 136),
    ("كوميكس", 134),
    ("ويبتون انجليزي", 137),
];
const STATUSES: &[(&str, i32)] = &[("مستمر", 79), ("مكتمل", 80), ("متوقف مؤقت", 81)];

pub struct MangaSwat {
    info: SourceInfo,
    net: Net,
    base_url: Mutex<String>,
    genres: Mutex<Option<Vec<GenreDto>>>,
}

#[derive(Default)]
struct SearchParams {
    sort: Option<SortSelection>,
    types: Vec<i32>,
    statuses: Vec<i32>,
    genre: Option<i64>,
}

impl MangaSwat {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: SOURCE_ID,
            name: SOURCE_NAME.to_owned(),
            lang: lang.to_owned(),
            supports_latest: true,
            is_configurable: true,
            display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
            base_url: Some(DEFAULT_BASE_URL.to_owned()),
            home_url: Some(DEFAULT_BASE_URL.to_owned()),
        };
        Self {
            info,
            net,
            base_url: Mutex::new(DEFAULT_BASE_URL.to_owned()),
            genres: Mutex::new(None),
        }
    }

    fn base_url(&self) -> String {
        self.base_url
            .lock()
            .map_or_else(|_| DEFAULT_BASE_URL.to_owned(), |guard| guard.clone())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.base_url();
        vec![Preference::EditTextPreference {
            key: Some(OVERRIDE_BASE_URL_PREF.to_owned()),
            title: Some(CUSTOM_URL_TITLE.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(DEFAULT_BASE_URL.to_owned()),
            dialog_title: Some(CUSTOM_URL_TITLE.to_owned()),
            dialog_message: Some(CUSTOM_URL_MESSAGE.to_owned()),
            text: None,
        }]
    }

    fn api_url(path: &str) -> String {
        format!("{API_URL}{path}")
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid json: {error}")))
    }

    async fn manga_list(
        &self,
        path: &str,
        page: i32,
        params: &[(&str, String)],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Self::api_url(path);
        url.push('?');
        for (key, value) in params {
            url.push_str(key);
            url.push('=');
            url.push_str(&encode_component(value));
            url.push('&');
        }
        url.push_str("page_size=100&page=");
        url.push_str(&page.to_string());
        let data: MangaListDto = self.get_json(url).await?;
        Ok(MangasPage {
            mangas: data
                .results
                .iter()
                .filter_map(crate::dto::MangaDto::to_smanga)
                .collect(),
            has_next_page: data.next.is_some(),
        })
    }

    async fn manga_details(&self, id: &str) -> Result<SManga, SourceError> {
        let url = Self::api_url(&format!("series/{id}/"));
        let details: MangaDetailsDto = self.get_json(url).await?;
        Ok(details.to_smanga())
    }

    fn chapter_id(chapter: &SChapter) -> String {
        chapter
            .url
            .strip_prefix("/chapters/")
            .unwrap_or(&chapter.url)
            .split('/')
            .next()
            .unwrap_or_default()
            .to_owned()
    }

    async fn get_chapter(&self, id: &str) -> Result<PageListDto, SourceError> {
        self.get_json(Self::api_url(&format!("chapters/{id}/")))
            .await
    }

    async fn chapter_list(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = Vec::new();
        let mut page = 1_i32;
        loop {
            let url = format!(
                "{}?order_by=-order&page_size=200&page={page}",
                Self::api_url(&format!("series/{}/chapters/", manga.url))
            );
            page += 1;
            let data: ChapterListDto = self.get_json(url).await?;
            chapters.extend(data.results.iter().map(crate::dto::ChapterDto::to_schapter));
            if data.next.is_none() {
                return Ok(chapters);
            }
        }
    }

    fn cached_genres(&self) -> Option<Vec<GenreDto>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_genres(&self) -> Result<Vec<GenreDto>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(genres);
        }
        let genres: Vec<GenreDto> = self.get_json(Self::api_url("genres/")).await?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Ok(genres)
    }

    fn build_filters(genres: Option<&[GenreDto]>) -> Vec<Filter> {
        let mut filters = vec![
            Filter::Sort {
                name: "الترتيب حسب".to_owned(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: Some(SortSelection {
                    index: 0,
                    ascending: false,
                }),
            },
            check_box_group("النوع", TYPES),
            check_box_group("الحالة", STATUSES),
        ];
        if let Some(genres) = genres.filter(|genres| !genres.is_empty()) {
            filters.push(Filter::Select {
                name: "التصنيف".to_owned(),
                values: std::iter::once("الكل".to_owned())
                    .chain(genres.iter().map(|genre| genre.name.clone()))
                    .collect(),
                default: 0,
            });
            return filters;
        }
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
        filters
    }

    fn search_params(filters: &[FilterChange], genres: Option<&[GenreDto]>) -> SearchParams {
        let mut params = SearchParams::default();
        for change in filters {
            match change.position {
                0 => params.sort = change.sort_state,
                1 => apply_group(&mut params.types, change, TYPES),
                2 => apply_group(&mut params.statuses, change, STATUSES),
                3 => {
                    if let Some(index) = change
                        .select_state
                        .and_then(|value| usize::try_from(value).ok())
                        .filter(|index| *index > 0)
                        && let Some(genre) = genres.and_then(|genres| genres.get(index - 1))
                    {
                        params.genre = Some(genre.id);
                    }
                }
                _ => {}
            }
        }
        params
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base_host = Url::parse(&self.base_url())
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned));
        if url.host_str().map(str::to_owned) != base_host {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        let Some(id) = segments
            .get(1)
            .and_then(|segment| segment.parse::<i64>().ok())
        else {
            return Ok(None);
        };
        let manga_id = match segments.first().copied() {
            Some("series") => id,
            Some("chapter") => self.get_chapter(&id.to_string()).await?.serie.id,
            _ => return Ok(None),
        };
        let mut manga = self.manga_details(&manga_id.to_string()).await?;
        manga.initialized = true;
        Ok(Some(manga))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn check_box_group(name: &str, options: &[(&str, i32)]) -> Filter {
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

fn apply_group(sink: &mut Vec<i32>, change: &FilterChange, options: &[(&str, i32)]) {
    let Some(inner) = change.group_change.as_deref() else {
        return;
    };
    if inner.check_box_state != Some(true) {
        return;
    }
    let Ok(index) = usize::try_from(inner.position) else {
        return;
    };
    if let Some((_, value)) = options.get(index) {
        sink.push(*value);
    }
}

fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let character = char::from(byte);
        if character.is_ascii_alphanumeric() || matches!(character, '-' | '.' | '_' | '~') {
            out.push(character);
        } else {
            out.push('%');
            let _formatted = write!(out, "{byte:02X}");
        }
    }
    out
}

#[async_trait]
impl Source for MangaSwat {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(Self::build_filters(Some(&genres)));
        }
        let _preload = self.load_genres().await;
        Ok(Self::build_filters(None))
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
                DEFAULT_BASE_URL.to_owned()
            } else {
                trimmed.trim_end_matches('/').to_owned()
            };
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(
            "series/",
            page,
            &[("order_by", "-followers_count".to_owned())],
        )
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list("series/releases/", page, &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = crate::dto::http_url(query) {
            return Ok(MangasPage {
                mangas: self.get_manga_by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        let genres = self.cached_genres();
        let params = Self::search_params(filters, genres.as_deref());
        let mut query_params: Vec<(&str, String)> = vec![("search", query.to_owned())];
        let sort = params.sort.unwrap_or(SortSelection {
            index: 0,
            ascending: false,
        });
        if let Ok(index) = usize::try_from(sort.index)
            && let Some((_, field)) = SORT_OPTIONS.get(index)
        {
            let value = if sort.ascending {
                (*field).to_owned()
            } else {
                format!("-{field}")
            };
            query_params.push(("order_by", value));
        }
        for kind in params.types {
            query_params.push(("type", kind.to_string()));
        }
        for status in params.statuses {
            query_params.push(("status", status.to_string()));
        }
        if let Some(genre) = params.genre {
            query_params.push(("genres", genre.to_string()));
        }
        let refs: Vec<(&str, String)> = query_params;
        self.manga_list("series/", page, &refs).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let updated = if fetch_details {
            self.manga_details(&manga.url).await?
        } else {
            manga.clone()
        };
        let mut updated = updated;
        updated.initialized = true;
        let chapters = if fetch_chapters {
            self.chapter_list(&manga).await?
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
        let base = self.base_url();
        let manga_url = manga.map(|manga| format!("{base}/series/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}/chapter/{}", Self::chapter_id(chapter))))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let mut pages = self.get_chapter(&Self::chapter_id(chapter)).await?.images;
        pages.sort_by_key(|page| page.order);
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(to_app_host(&page.image)),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_ids_strip_the_api_prefix() {
        let chapter = SChapter {
            url: "/chapters/1768766//".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(MangaSwat::chapter_id(&chapter), "1768766");
        let other = SChapter {
            url: "/chapters/42/slug/".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(MangaSwat::chapter_id(&other), "42");
    }

    #[test]
    fn sort_filters_negate_unless_ascending() {
        let changes = [
            FilterChange {
                position: 0,
                sort_state: Some(SortSelection {
                    index: 1,
                    ascending: false,
                }),
                ..FilterChange::default()
            },
            FilterChange {
                position: 0,
                sort_state: Some(SortSelection {
                    index: 5,
                    ascending: true,
                }),
                ..FilterChange::default()
            },
        ];
        let params = MangaSwat::search_params(&changes[1..], None);
        assert_eq!(params.sort.map(|sort| sort.index), Some(5));
    }
}
