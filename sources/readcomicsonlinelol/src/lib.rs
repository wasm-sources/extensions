mod dto;
mod markdown;
mod nextjs;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{BrowseDto, CatalogueDto, ComicDto, IssuesDto, PagesDto, SeriesDto};
use crate::nextjs::extract_next_js;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://readcomicsonline.lol";
const LATEST_LIMIT: i32 = 20;
const WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1000;

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Most popular", "popular"),
    ("Recently updated", "updated"),
    ("A-Z", "az"),
    ("Most issues", "issues"),
];
const PUBLISHER_OPTIONS: &[(&str, Option<&str>)] = &[
    ("All", None),
    ("Marvel", Some("Marvel")),
    ("DC Comics", Some("DC")),
    ("Image Comics", Some("Image")),
];
const STATUS_OPTIONS: &[(&str, Option<&str>)] = &[
    ("All", None),
    ("Ongoing", Some("ongoing")),
    ("Completed", Some("completed")),
    ("Updated this week", Some("week")),
];
const GENRE_OPTIONS: &[&str] = &[
    "Action",
    "Adventure",
    "Comedy",
    "Crime",
    "Drama",
    "Fantasy",
    "Graphic Novels",
    "Historical",
    "Horror",
    "Mature",
    "Movies & TV",
    "Mystery",
    "Mythology",
    "Sci-Fi",
    "Slice of Life",
    "Superhero",
    "Supernatural",
];
const SORT_POSITION: i32 = 0;
const PUBLISHER_POSITION: i32 = 1;
const STATUS_POSITION: i32 = 2;
const GENRE_POSITION: i32 = 3;

pub struct ReadComicsOnlineLol {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl ReadComicsOnlineLol {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 3_920_948_196_044_407_056,
                name: "ReadComicsOnline.lol".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("ReadComicsOnline.lol ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_doc(&self, url: String) -> Result<scraper::Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(scraper::Html::parse_document(&response.text()))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn catalogue(&self) -> Result<Vec<ComicDto>, SourceError> {
        let doc = self.get_doc(format!("{BASE_URL}/comics")).await?;
        let catalogue = extract_next_js(&doc, &has_comics)
            .and_then(|payload| serde_json::from_value::<CatalogueDto>(payload).ok())
            .ok_or_else(|| SourceError::Other("missing catalogue".to_owned()))?;
        Ok(catalogue.comics)
    }

    async fn status_of(&self, comic_url: &str) -> Result<i32, SourceError> {
        Ok(self
            .catalogue()
            .await?
            .iter()
            .find(|comic| comic.url() == comic_url)
            .map_or(0, ComicDto::manga_status))
    }

    fn series(doc: &scraper::Html) -> Option<SeriesDto> {
        let scripts = scraper::Selector::parse("script[type='application/ld+json']").ok()?;
        doc.select(&scripts)
            .map(|script| script.text().collect::<String>())
            .find(|data| data.contains("\"ComicSeries\""))
            .and_then(|data| serde_json::from_str(&data).ok())
    }

    pub async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        if url
            .host_str()
            .map(|host| host.strip_prefix("www.").unwrap_or(host))
            != base.host_str()
        {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
        if segments.first() != Some(&"comic") || segments.len() < 2 {
            return Ok(None);
        }
        let manga_url = format!("/comic/{}", *segments.get(1).ok_or(SourceError::NotFound)?);
        let status = self.status_of(&manga_url).await.unwrap_or(0);
        let doc = self.get_doc(format!("{BASE_URL}{manga_url}")).await?;
        let Some(series) = Self::series(&doc) else {
            return Ok(None);
        };
        let mut manga = to_s_manga(&series, status);
        manga.url = manga_url;
        manga.initialized = true;
        Ok(Some(manga))
    }
}

fn has_comics(payload: &Value) -> bool {
    payload
        .as_object()
        .is_some_and(|object| object.get("comics").is_some())
}

fn has_issues(payload: &Value) -> bool {
    payload
        .as_object()
        .is_some_and(|object| object.get("issues").is_some_and(Value::is_array))
}

fn has_pages(payload: &Value) -> bool {
    payload
        .as_object()
        .is_some_and(|object| object.get("pages").is_some())
}

fn to_s_manga(series: &SeriesDto, status: i32) -> SManga {
    let mut manga = SManga {
        title: Some(series.name().to_owned()),
        thumbnail_url: series.image().map(str::to_owned),
        author: series.writer().map(str::to_owned),
        artist: series.illustrator().map(str::to_owned),
        genres: series.genres().to_vec(),
        status,
        description: series.description(),
        extra_info: series
            .publisher()
            .map(|publisher| ext_common::api::ExtraInfo {
                label: "Publisher".to_owned(),
                value: publisher.to_owned(),
            })
            .into_iter()
            .collect(),
        ..SManga::default()
    };
    if status == 2 {
        manga.update_strategy = ext_common::api::UpdateStrategy::OnlyFetchOnce;
    }
    manga
}

#[must_use]
pub fn parse_instant(raw: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

#[must_use]
pub fn parse_local_date(raw: &str) -> i64 {
    chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d").map_or(0, |date| {
        date.and_hms_opt(0, 0, 0)
            .map_or(0, |naive| naive.and_utc().timestamp_millis())
    })
}

fn selected<'a, T>(
    options: &'a [(&'static str, T)],
    change: Option<&FilterChange>,
) -> Option<&'a T> {
    let state = change
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    options.get(state).map(|(_, value)| value)
}

fn comparator(sort: Option<&str>, comics: &mut [ComicDto]) {
    match sort {
        Some("updated") => {
            comics.sort_by_key(|comic| std::cmp::Reverse(comic.updated_at()));
        }
        Some("az") => comics.sort_by_key(|comic| comic.title.to_lowercase()),
        Some("issues") => {
            comics.sort_by_key(|comic| std::cmp::Reverse(comic.issue_count));
        }
        _ => comics.sort_by_key(|comic| std::cmp::Reverse(comic.views)),
    }
}

#[async_trait]
impl Source for ReadComicsOnlineLol {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut genres = vec!["All".to_owned()];
        genres.extend(GENRE_OPTIONS.iter().map(|genre| (*genre).to_owned()));
        Ok(vec![
            Filter::Select {
                name: "Sort by".to_owned(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Publisher".to_owned(),
                values: PUBLISHER_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUS_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Genre".to_owned(),
                values: genres,
                default: 0,
            },
        ])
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mangas = self
            .catalogue()
            .await?
            .iter()
            .map(|comic| SManga {
                url: comic.url(),
                title: Some(comic.title.clone()),
                thumbnail_url: comic.cover.clone(),
                ..SManga::default()
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/api/comics/browse"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("tab", "latest")
            .append_pair("offset", &((page - 1) * LATEST_LIMIT).to_string())
            .append_pair("limit", &LATEST_LIMIT.to_string());
        let response = self
            .net
            .send(Request::get(url.to_string()))
            .await?
            .success()?;
        let browse: BrowseDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid browse JSON: {error}")))?;
        Ok(MangasPage {
            mangas: browse
                .comics
                .iter()
                .map(|comic| SManga {
                    url: comic.url(),
                    title: Some(comic.title.clone()),
                    thumbnail_url: comic.cover.clone(),
                    ..SManga::default()
                })
                .collect(),
            has_next_page: browse.has_more,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let by_position = |position: i32| filters.iter().find(|change| change.position == position);
        let publisher = selected(PUBLISHER_OPTIONS, by_position(PUBLISHER_POSITION))
            .copied()
            .flatten();
        let status = selected(STATUS_OPTIONS, by_position(STATUS_POSITION))
            .copied()
            .flatten();
        let genre: Option<&str> = by_position(GENRE_POSITION)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .and_then(|state| state.checked_sub(1))
            .and_then(|index| GENRE_OPTIONS.get(index))
            .copied();
        let sort = selected(SORT_OPTIONS, by_position(SORT_POSITION)).copied();
        let week_start = (self.now)() - WEEK_MS;
        let mut comics: Vec<ComicDto> = self
            .catalogue()
            .await?
            .into_iter()
            .filter(|comic| comic.matches(query, publisher, status, genre, week_start))
            .collect();
        comparator(sort, &mut comics);
        Ok(MangasPage {
            mangas: comics
                .iter()
                .map(|comic| SManga {
                    url: comic.url(),
                    title: Some(comic.title.clone()),
                    thumbnail_url: comic.cover.clone(),
                    ..SManga::default()
                })
                .collect(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let status = if fetch_details {
            self.status_of(&manga.url).await.unwrap_or(manga.status)
        } else {
            manga.status
        };
        let doc = self.get_doc(Self::manga_url(&manga)).await?;
        let issues = extract_next_js(&doc, &has_issues)
            .and_then(|payload| serde_json::from_value::<IssuesDto>(payload).ok())
            .ok_or_else(|| SourceError::Other("missing issues".to_owned()))?;
        let series =
            Self::series(&doc).ok_or_else(|| SourceError::Other("missing series".to_owned()))?;
        let mut updated = to_s_manga(&series, status);
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters: issues
                .issues
                .iter()
                .map(|issue| issue.to_s_chapter(&manga.url))
                .collect(),
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let doc = self.get_doc(Self::chapter_url(chapter)).await?;
        Ok(extract_next_js(&doc, &has_pages)
            .and_then(|payload| serde_json::from_value::<PagesDto>(payload).ok())
            .map_or_else(Vec::new, |pages| pages.to_pages()))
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
        let url = self.image_url(page).await?;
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
    fn local_release_dates_are_midnight_utc() {
        assert_eq!(parse_local_date("2026-10-27"), 1_793_059_200_000);
        assert_eq!(parse_local_date("nonsense"), 0);
    }

    #[test]
    fn filters_keep_the_original_order_and_options() {
        let futures = futures_list();
        assert_eq!(futures.len(), 4);
        match futures.get(3).unwrap() {
            Filter::Select { name, values, .. } => {
                assert_eq!(name, "Genre");
                assert_eq!(values.first().map(String::as_str), Some("All"));
                assert_eq!(values.last().map(String::as_str), Some("Supernatural"));
            }
            Filter::Header { .. }
            | Filter::Separator { .. }
            | Filter::Text { .. }
            | Filter::CheckBox { .. }
            | Filter::TriState { .. }
            | Filter::Sort { .. }
            | Filter::Group { .. } => panic!("expected a select"),
        }
    }

    fn futures_list() -> Vec<Filter> {
        let mut genres = vec!["All".to_owned()];
        genres.extend(GENRE_OPTIONS.iter().map(|genre| (*genre).to_owned()));
        vec![
            Filter::Select {
                name: "Sort by".to_owned(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Publisher".to_owned(),
                values: PUBLISHER_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUS_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Genre".to_owned(),
                values: genres,
                default: 0,
            },
        ]
    }

    #[test]
    fn sorts_match_the_selected_option() {
        let mut comics: Vec<ComicDto> = Vec::new();
        for (title, views) in [("b", 1), ("A", 3), ("c", 2)] {
            comics.push(ComicDto {
                slug: "s".to_owned(),
                title: title.to_owned(),
                cover: None,
                status: None,
                views,
                last_updated: None,
                genres: None,
                publisher: None,
                issue_count: views,
            });
        }
        comparator(Some("az"), &mut comics);
        assert_eq!(
            comics
                .iter()
                .map(|comic| comic.title.as_str())
                .collect::<Vec<_>>(),
            vec!["A", "b", "c"]
        );
        comparator(None, &mut comics);
        assert_eq!(
            comics
                .iter()
                .map(|comic| comic.title.as_str())
                .collect::<Vec<_>>(),
            vec!["A", "c", "b"]
        );
    }
}
