mod dto;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, SortSelection, Source, SourceError, SourceInfo, TriState,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterList, ComicPage, GenreOption, ReaderPage, SearchPage, SvelteData};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SOURCE_ID: i64 = 8_884_734_022_171_711_706;
const BASE_URL: &str = "https://kurotoon.com";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const SORTS: &[(&str, &str)] = &[
    ("อัปเดตล่าสุด", "updatedAt"),
    ("วันที่สร้าง", "createdAt"),
    ("ชื่อเรื่อง", "title"),
    ("ยอดเข้าชม", "views"),
];

const STATUSES: &[(&str, &str)] = &[
    ("ทั้งหมด", ""),
    ("กำลังเผยแพร่", "Ongoing"),
    ("จบแล้ว", "Completed"),
    ("หยุดพักชั่วคราว", "Hiatus"),
    ("ยกเลิก", "Cancelled"),
];

const TYPES: &[(&str, &str)] = &[
    ("ทั้งหมด", ""),
    ("Manga", "Manga"),
    ("Manhwa", "Manhwa"),
    ("Manhua", "Manhua"),
];

pub struct KuroToon {
    info: SourceInfo,
    net: Net,
    _now: Clock,
    genres: Mutex<Option<Vec<GenreOption>>>,
}

impl KuroToon {
    #[must_use]
    pub fn new(net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "KuroToon".to_owned(),
                lang: "th".to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: "KuroToon (TH)".to_owned(),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
            genres: Mutex::new(None),
        }
    }

    async fn get_data<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        params: &[(&str, &str)],
    ) -> Result<T, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/{path}/__data.json"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        if !params.is_empty() {
            let mut pairs = url.query_pairs_mut();
            for (k, v) in params {
                pairs.append_pair(k, v);
            }
        }
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let svelte: SvelteData = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let json = svelte.to_json()?;
        serde_json::from_value(json).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn load_genres(&self) -> Result<Vec<GenreOption>, SourceError> {
        if let Some(cached) = self.genres.lock().ok().and_then(|guard| guard.clone()) {
            return Ok(cached);
        }
        let page: SearchPage = self.get_data("search", &[]).await?;
        let filtered: Vec<GenreOption> = page
            .filter_options
            .genres
            .into_iter()
            .filter(|option| option.count > 0)
            .collect();
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(filtered.clone());
        }
        Ok(filtered)
    }

    fn build_filters(genres: Option<&[GenreOption]>) -> Vec<Filter> {
        let genre_filters = genres
            .unwrap_or_default()
            .iter()
            .map(|option| Filter::TriState {
                name: option.label.clone(),
                default: TriState::Ignore,
            })
            .collect();
        let mut filters = vec![
            Filter::Sort {
                name: "เรียงตาม".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: Some(SortSelection {
                    index: 0,
                    ascending: false,
                }),
            },
            Filter::Select {
                name: "สถานะ".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "ประเภท".to_owned(),
                values: TYPES.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Group {
                name: "แนว".to_owned(),
                filters: genre_filters,
            },
        ];
        if genres.is_none() {
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: FILTER_HINT.to_owned(),
            });
        }
        filters
    }

    async fn get_chapter_list(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let url = Url::parse(&format!("{BASE_URL}/api/v1/comics/{}/chapters", manga.url))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let list: ChapterList = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        list.chapters
            .iter()
            .map(dto::Chapter::to_schapter)
            .collect()
    }
}

#[async_trait]
impl Source for KuroToon {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.genres.lock().ok().and_then(|guard| guard.clone()) {
            return Ok(Self::build_filters(Some(&genres)));
        }
        let initial = Self::build_filters(None);
        let _preload = self.load_genres().await;
        Ok(initial)
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let page_str = page.to_string();
        let result: SearchPage = self
            .get_data("search", &[("page", &page_str), ("sort", "views")])
            .await?;
        Ok(MangasPage {
            mangas: result
                .search_results
                .iter()
                .map(|comic| comic.to_smanga(false))
                .collect(),
            has_next_page: result.pagination.has_next,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let page_str = page.to_string();
        let result: SearchPage = self.get_data("search", &[("page", &page_str)]).await?;
        Ok(MangasPage {
            mangas: result
                .search_results
                .iter()
                .map(|comic| comic.to_smanga(false))
                .collect(),
            has_next_page: result.pagination.has_next,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort_sel = filters
            .iter()
            .rev()
            .find(|change| change.position == 0)
            .and_then(|change| change.sort_state.as_ref());
        let (sort_val, order_val) = sort_sel.map_or(("updatedAt", "desc"), |sel| {
            let idx = usize::try_from(sel.index).unwrap_or(0);
            let sort = SORTS.get(idx).map_or("updatedAt", |(_, v)| *v);
            let order = if sel.ascending { "asc" } else { "desc" };
            (sort, order)
        });
        let status_idx = filters
            .iter()
            .rev()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(0);
        let status_val = STATUSES.get(status_idx).map_or("", |(_, v)| *v);

        let type_idx = filters
            .iter()
            .rev()
            .find(|change| change.position == 2)
            .and_then(|change| change.select_state)
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(0);
        let type_val = TYPES.get(type_idx).map_or("", |(_, v)| *v);

        let has_genre_changes = filters.iter().any(|change| change.position == 3);
        let genres = if has_genre_changes {
            self.load_genres().await.unwrap_or_default()
        } else {
            self.genres
                .lock()
                .ok()
                .and_then(|guard| guard.clone())
                .unwrap_or_default()
        };
        let mut states = vec![TriState::Ignore; genres.len()];
        for change in filters {
            if change.position == 3
                && let Some(inner) = change.group_change.as_deref()
                && let Ok(idx) = usize::try_from(inner.position)
                && let Some(slot) = states.get_mut(idx)
                && let Some(tri) = inner.tri_state
            {
                *slot = tri;
            }
        }
        let included: Vec<&str> = genres
            .iter()
            .zip(&states)
            .filter_map(|(opt, tri)| (*tri == TriState::Include).then_some(opt.value.as_str()))
            .collect();
        let excluded: Vec<&str> = genres
            .iter()
            .zip(&states)
            .filter_map(|(opt, tri)| (*tri == TriState::Exclude).then_some(opt.value.as_str()))
            .collect();
        let genre_param = included.join(",");
        let exclude_genre_param = excluded.join(",");
        let page_str = page.to_string();

        let result: SearchPage = self
            .get_data(
                "search",
                &[
                    ("page", &page_str),
                    ("search", query),
                    ("sort", sort_val),
                    ("order", order_val),
                    ("status", status_val),
                    ("type", type_val),
                    ("genre", &genre_param),
                    ("exclude_genre", &exclude_genre_param),
                ],
            )
            .await?;
        Ok(MangasPage {
            mangas: result
                .search_results
                .iter()
                .map(|comic| comic.to_smanga(false))
                .collect(),
            has_next_page: result.pagination.has_next,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let updated_manga = if fetch_details {
            let page: ComicPage = self.get_data(&format!("comic/{}", manga.url), &[]).await?;
            page.comic.to_smanga(true)
        } else {
            manga.clone()
        };
        let updated_chapters = if fetch_chapters {
            self.get_chapter_list(&manga).await?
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
        Ok((
            manga.map(|item| format!("{BASE_URL}/comic/{}/", item.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/read/{}/", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let page: ReaderPage = self.get_data(&format!("read/{}", chapter.url), &[]).await?;
        Ok(page
            .chapter
            .images
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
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

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Ok(false);
        };
        if parsed.host_str() != Some("kurotoon.com") {
            return Ok(false);
        }
        let mut segments = parsed.path_segments().into_iter().flatten();
        let first = segments.next();
        let second = segments.next().filter(|seg| !seg.is_empty());
        Ok(matches!(first, Some("comic" | "read")) && second.is_some())
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let Ok(parsed) = Url::parse(url) else {
            return Err(SourceError::NotFound);
        };
        if parsed.host_str() != Some("kurotoon.com") {
            return Err(SourceError::NotFound);
        }
        let mut segments = parsed.path_segments().into_iter().flatten();
        let first = segments.next();
        let second = segments.next().filter(|seg| !seg.is_empty());
        let comic_slug = match (first, second) {
            (Some("comic"), Some(slug)) => slug.to_owned(),
            (Some("read"), Some(slug)) => {
                let page: ReaderPage = self.get_data(&format!("read/{slug}"), &[]).await?;
                page.comic.slug
            }
            _ => return Err(SourceError::NotFound),
        };
        let stub = SManga {
            url: comic_slug,
            title: Some(String::new()),
            ..Default::default()
        };
        let updated = self.manga_update(stub, Vec::new(), true, false).await?;
        Ok(ResolvedResource::Manga {
            manga: updated.manga,
            chapter: None,
        })
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}
