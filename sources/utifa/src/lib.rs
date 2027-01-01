#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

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
    ApiResponse, CategoryDto, ChapterPagesDto, MangaDto, MangaListBody, MangaPageDto,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://bx.yaimer.com";
const SOURCE_ID: i64 = 312_206_349_505_621_113;
const PAGE_SIZE: i32 = 24;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const RESIGNED_TTL: i64 = 25 * 60 * 1000;

struct ResignedPages {
    chapter_id: String,
    fetched_at: i64,
    urls: Vec<Url>,
}

struct Query {
    keyword: Option<String>,
    order_by: String,
    order: String,
    theme: Option<String>,
    grade: Option<String>,
    update_status: Option<String>,
}

impl Query {
    fn newest(order_by: &str) -> Self {
        Self {
            keyword: None,
            order_by: order_by.to_owned(),
            order: "desc".to_owned(),
            theme: None,
            grade: None,
            update_status: None,
        }
    }
}

pub struct Utifa {
    info: SourceInfo,
    net: Net,
    now: Clock,
    categories: Mutex<Option<Vec<CategoryDto>>>,
    resigned: Mutex<Option<ResignedPages>>,
}

fn api_url() -> String {
    format!("{BASE_URL}/api")
}

fn xhr(request: Request) -> Request {
    request.header("X-Requested-With", "XMLHttpRequest")
}

fn chapter_pages_url(chapter_id: &str) -> Result<Url, SourceError> {
    let mut url = Url::parse(&format!("{}/manga/common/getChapterList", api_url()))
        .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))?;
    url.query_pairs_mut().append_pair("chapterId", chapter_id);
    Ok(url)
}

fn change_at(changes: &[FilterChange], position: usize) -> Option<&FilterChange> {
    let position = i32::try_from(position).unwrap_or(i32::MAX);
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
}

fn selected_value(category: &CategoryDto, index: i32) -> Option<&str> {
    usize::try_from(index)
        .ok()
        .and_then(|index| category.value.get(index))
        .map(|option| option.value.as_str())
}

fn sort_columns(categories: &[CategoryDto], changes: &[FilterChange]) -> (String, String) {
    let Some(index) = categories
        .iter()
        .position(|category| category.key == "orderBy")
    else {
        return ("views".to_owned(), "desc".to_owned());
    };
    let Some(category) = categories.get(index) else {
        return ("views".to_owned(), "desc".to_owned());
    };
    let default = category
        .value
        .iter()
        .position(|option| option.value == "views")
        .map_or(0, |index| i32::try_from(index).unwrap_or(0));
    let (selected, ascending) = change_at(changes, index)
        .and_then(|change| change.sort_state)
        .map_or((default, false), |selection| {
            (selection.index, selection.ascending)
        });
    let order_by = selected_value(category, selected)
        .unwrap_or("views")
        .to_owned();
    let order = if ascending { "asc" } else { "desc" };
    (order_by, order.to_owned())
}

fn category_value(
    categories: &[CategoryDto],
    changes: &[FilterChange],
    key: &str,
) -> Option<String> {
    let index = categories.iter().position(|category| category.key == key)?;
    let selected = change_at(changes, index)
        .and_then(|change| change.select_state)
        .unwrap_or(0);
    selected_value(categories.get(index)?, selected)
        .filter(|value| *value != "all")
        .map(str::to_owned)
}

fn build_filters(categories: &[CategoryDto]) -> Vec<Filter> {
    categories
        .iter()
        .map(|category| {
            let values = category
                .value
                .iter()
                .map(|option| option.label.clone())
                .collect();
            if category.key == "orderBy" {
                let default = category
                    .value
                    .iter()
                    .position(|option| option.value == "views")
                    .map_or(0, |index| i32::try_from(index).unwrap_or(0));
                Filter::Sort {
                    name: category.label.clone(),
                    values,
                    default: Some(SortSelection {
                        index: default,
                        ascending: false,
                    }),
                }
            } else {
                Filter::Select {
                    name: category.label.clone(),
                    values,
                    default: 0,
                }
            }
        })
        .collect()
}

impl Utifa {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Utifa".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Utifa ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            categories: Mutex::new(None),
            resigned: Mutex::new(None),
        }
    }

    fn cached_categories(&self) -> Option<Vec<CategoryDto>> {
        self.categories.lock().ok().and_then(|guard| guard.clone())
    }

    fn store_categories(&self, categories: Vec<CategoryDto>) {
        if let Ok(mut guard) = self.categories.lock() {
            *guard = Some(categories);
        }
    }

    async fn get_data<T: DeserializeOwned>(&self, request: Request) -> Result<T, SourceError> {
        let response = self.net.send(request).await?.success()?;
        let parsed: ApiResponse<T> = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid json response: {error}")))?;
        parsed.data.ok_or(SourceError::Other(parsed.message))
    }

    async fn load_categories(&self) -> Result<Vec<CategoryDto>, SourceError> {
        self.get_data(xhr(Request::get(format!(
            "{}/manga/common/categoryTree",
            api_url()
        ))))
        .await
    }

    async fn manga_list(&self, page: i32, query: &Query) -> Result<MangasPage, SourceError> {
        let body = MangaListBody {
            page_num: page,
            page_size: PAGE_SIZE,
            keyword: query.keyword.as_deref(),
            order_by: &query.order_by,
            order: &query.order,
            theme: query.theme.as_deref(),
            grade: query.grade.as_deref(),
            update_status: query.update_status.as_deref(),
        };
        let payload = serde_json::to_vec(&body)
            .map_err(|error| SourceError::Other(format!("invalid request body: {error}")))?;
        let request = xhr(Request::post(
            format!("{}/manga/common/list", api_url()),
            payload,
        ))
        .header("Content-Type", "application/json");
        let data: MangaPageDto = self.get_data(request).await?;
        let api = api_url();
        Ok(MangasPage {
            mangas: data
                .records
                .iter()
                .map(|record| record.to_smanga(&api))
                .collect(),
            has_next_page: data.current < data.pages,
        })
    }

    async fn chapter_pages(&self, chapter_id: &str) -> Result<ChapterPagesDto, SourceError> {
        let url = chapter_pages_url(chapter_id)?;
        self.get_data(xhr(Request::get(url.as_str()))).await
    }

    async fn resigned_pages(&self, chapter_id: &str) -> Result<Vec<Url>, SourceError> {
        let now = (self.now)();
        if let Ok(guard) = self.resigned.lock()
            && let Some(resigned) = guard.as_ref()
            && resigned.chapter_id == chapter_id
            && now - resigned.fetched_at < RESIGNED_TTL
        {
            return Ok(resigned.urls.clone());
        }
        let api = api_url();
        let urls: Vec<Url> = self
            .chapter_pages(chapter_id)
            .await?
            .chapters
            .iter()
            .filter_map(|file| Url::parse(&format!("{api}{}", file.url)).ok())
            .collect();
        if let Ok(mut guard) = self.resigned.lock() {
            *guard = Some(ResignedPages {
                chapter_id: chapter_id.to_owned(),
                fetched_at: now,
                urls: urls.clone(),
            });
        }
        Ok(urls)
    }

    async fn resign(&self, failed: &str) -> Result<Option<String>, SourceError> {
        let parsed = Url::parse(failed)
            .map_err(|error| SourceError::Other(format!("invalid image url: {error}")))?;
        let Some(chapter_id) = parsed.fragment().map(str::to_owned) else {
            return Ok(None);
        };
        let path = parsed.path().to_owned();
        let fresh = self
            .resigned_pages(&chapter_id)
            .await?
            .into_iter()
            .find(|url| url.path() == path)
            .ok_or_else(|| SourceError::Other(format!("Page not found in chapter {chapter_id}")))?;
        Ok(Some(fresh.to_string()))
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

#[async_trait]
impl Source for Utifa {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(categories) = self.cached_categories() {
            return Ok(build_filters(&categories));
        }
        if let Ok(categories) = self.load_categories().await {
            self.store_categories(categories);
        }
        Ok(vec![Filter::Header {
            name: FILTER_HINT.to_owned(),
        }])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(page, &Query::newest("views")).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(page, &Query::newest("updateTime")).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let categories = self.cached_categories().unwrap_or_default();
        let (order_by, order) = sort_columns(&categories, changes);
        let keyword = query.trim();
        let query = Query {
            keyword: (!keyword.is_empty()).then(|| keyword.to_owned()),
            order_by,
            order,
            theme: category_value(&categories, changes, "theme"),
            grade: category_value(&categories, changes, "grade"),
            update_status: category_value(&categories, changes, "updateStatus"),
        };
        self.manga_list(page, &query).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut url = Url::parse(&format!("{}/manga/common/get", api_url()))
            .map_err(|error| SourceError::Other(format!("invalid api url: {error}")))?;
        url.query_pairs_mut().append_pair("id", &manga.url);
        let data: MangaDto = self.get_data(xhr(Request::get(url.as_str()))).await?;
        let api = api_url();
        Ok(MangaUpdate {
            manga: {
                let mut manga = data.to_smanga(&api);
                manga.initialized = true;
                manga
            },
            chapters: data
                .chapters
                .iter()
                .rev()
                .map(dto::ChapterDto::to_schapter)
                .collect(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}/manga/detail/{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/manga/chapter/{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let data = self.chapter_pages(&chapter.url).await?;
        let api = api_url();
        Ok(data
            .chapters
            .iter()
            .enumerate()
            .map(|(index, file)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{api}{}#{}", file.url, chapter.url)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
        let target = url.split('#').next().unwrap_or(&url).to_owned();
        let response = self.net.send(Request::get(target)).await?;
        let response = if response.code == 403 {
            match self.resign(&url).await? {
                Some(fresh) => self.net.send(Request::get(fresh)).await?,
                None => response,
            }
        } else {
            response
        };
        let fetched = response.success()?.into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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
    use crate::dto::CategoryOptionDto;

    fn category(key: &str, options: &[(&str, &str)]) -> CategoryDto {
        CategoryDto {
            key: key.to_owned(),
            label: key.to_owned(),
            value: options
                .iter()
                .map(|(label, value)| CategoryOptionDto {
                    label: (*label).to_owned(),
                    value: (*value).to_owned(),
                })
                .collect(),
        }
    }

    fn tree() -> Vec<CategoryDto> {
        vec![
            category("theme", &[("All", "all"), ("Romance", "romance")]),
            category(
                "orderBy",
                &[
                    ("Title", "title"),
                    ("Views", "views"),
                    ("Added", "createTime"),
                ],
            ),
        ]
    }

    #[test]
    fn builds_a_select_and_a_sort_filter_in_tree_order() {
        let filters = build_filters(&tree());
        assert_eq!(filters.len(), 2);
        assert!(matches!(
            filters.first().unwrap(),
            Filter::Select { default: 0, .. }
        ));
        assert!(matches!(
            filters.get(1).unwrap(),
            Filter::Sort {
                default: Some(SortSelection {
                    index: 1,
                    ascending: false
                }),
                ..
            }
        ));
    }

    #[test]
    fn defaults_to_views_and_descending_without_changes() {
        assert_eq!(
            sort_columns(&tree(), &[]),
            ("views".to_owned(), "desc".to_owned())
        );
    }

    #[test]
    fn uses_the_selected_sort_option() {
        let changes = vec![FilterChange {
            position: 1,
            sort_state: Some(SortSelection {
                index: 2,
                ascending: true,
            }),
            ..FilterChange::default()
        }];
        assert_eq!(
            sort_columns(&tree(), &changes),
            ("createTime".to_owned(), "asc".to_owned())
        );
    }

    #[test]
    fn drops_the_all_category_option() {
        let changes = vec![FilterChange {
            position: 0,
            select_state: Some(0),
            ..FilterChange::default()
        }];
        assert_eq!(category_value(&tree(), &changes, "theme"), None);
        let changes = vec![FilterChange {
            position: 0,
            select_state: Some(1),
            ..FilterChange::default()
        }];
        assert_eq!(
            category_value(&tree(), &changes, "theme"),
            Some("romance".to_owned())
        );
    }

    #[test]
    fn falls_back_when_the_tree_is_missing() {
        assert_eq!(
            sort_columns(&[], &[]),
            ("views".to_owned(), "desc".to_owned())
        );
        assert_eq!(category_value(&[], &[], "theme"), None);
    }

    #[test]
    fn builds_the_detail_url_with_an_encoded_id() {
        let mut url = Url::parse("https://example.org/api/manga/common/get").unwrap();
        url.query_pairs_mut().append_pair("id", "/zzzz-missing");
        assert_eq!(
            url.as_str(),
            "https://example.org/api/manga/common/get?id=%2Fzzzz-missing"
        );
    }
}
