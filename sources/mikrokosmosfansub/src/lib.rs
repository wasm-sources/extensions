mod api;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::api::{ChapterList, Series, SeriesList};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mikrokosmos.fans";
const SOURCE_ID: i64 = 2_294_150_032_592_593_429;

const TYPES: &[&str] = &["Manhwa", "Webtoon", "Manga", "Manhua"];
const STATUSES: &[&str] = &["Devam Ediyor", "Tamamlandı"];

pub struct MikrokosmosFansub {
    info: SourceInfo,
    net: Net,
}

impl MikrokosmosFansub {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Mikrokosmos Fansub".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Mikrokosmos Fansub ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn fetch_series(&self) -> Result<Vec<Series>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/api/series")))
            .await?
            .success()?;
        let list: SeriesList = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid series json: {error}")))?;
        Ok(list
            .data
            .into_iter()
            .filter(|series| !series.is_draft && series.kind != "Web Novel")
            .collect())
    }

    async fn fetch_chapters(&self, slug: &str) -> Result<Vec<api::Chapter>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!(
                "{BASE_URL}/api/series?seriesId={slug}"
            )))
            .await?
            .success()?;
        let list: ChapterList = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid chapters json: {error}")))?;
        Ok(list.chapters)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn to_mangas_page(series: &[Series]) -> MangasPage {
        MangasPage {
            mangas: series.iter().map(Series::to_smanga).collect(),
            has_next_page: false,
        }
    }
}

#[async_trait]
impl Source for MikrokosmosFansub {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut types = vec!["Tümü".to_owned()];
        types.extend(TYPES.iter().map(|kind| (*kind).to_owned()));
        let mut statuses = vec!["Tümü".to_owned()];
        statuses.extend(STATUSES.iter().map(|status| (*status).to_owned()));
        Ok(vec![
            Filter::Select {
                name: "Tür".to_owned(),
                values: types,
                default: 0,
            },
            Filter::Select {
                name: "Durum".to_owned(),
                values: statuses,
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
        let mut series = self.fetch_series().await?;
        series.sort_by(|a, b| b.rating.total_cmp(&a.rating));
        Ok(Self::to_mangas_page(&series))
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mut series = self.fetch_series().await?;
        series.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        Ok(Self::to_mangas_page(&series))
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(result) = self.url_search(query).await? {
            return Ok(result);
        }
        let kind = select_value(filters, 0, TYPES);
        let status = select_value(filters, 1, STATUSES);
        let mut series: Vec<Series> = self
            .fetch_series()
            .await?
            .into_iter()
            .filter(|series| {
                series.title.to_lowercase().contains(&query.to_lowercase())
                    && kind.as_deref().is_none_or(|kind| series.kind == kind)
                    && status
                        .as_deref()
                        .is_none_or(|status| series.status.as_deref() == Some(status))
            })
            .collect();
        series.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        Ok(Self::to_mangas_page(&series))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = if fetch_details {
            self.fetch_series()
                .await?
                .iter()
                .find(|series| series.slug == manga.url)
                .map(Series::to_smanga)
                .ok_or_else(|| {
                    SourceError::Other(
                        "Collection contains no element matching the predicate".to_owned(),
                    )
                })?
        } else {
            manga.clone()
        };
        let chapters = if fetch_chapters {
            let mut found = self.fetch_chapters(&manga.url).await?;
            found.sort_by(|a, b| {
                b.number
                    .total_cmp(&a.number)
                    .then_with(|| b.published_date.cmp(&a.published_date))
            });
            found
                .iter()
                .map(|chapter| chapter.to_schapter(&manga.url))
                .collect()
        } else {
            chapters
        };
        let mut details = details;
        details.initialized = true;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/#/seri/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/#/oku/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (slug, id) = chapter
            .url
            .split_once('/')
            .ok_or_else(|| SourceError::Other("invalid chapter url".to_owned()))?;
        let found = self
            .fetch_chapters(slug)
            .await?
            .into_iter()
            .find(|candidate| candidate.id == id)
            .ok_or_else(|| {
                SourceError::Other(
                    "Collection contains no element matching the predicate".to_owned(),
                )
            })?;
        Ok(found
            .images
            .iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url.clone()),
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

impl MikrokosmosFansub {
    async fn url_search(&self, query: &str) -> Result<Option<MangasPage>, SourceError> {
        let Ok(url) = Url::parse(query) else {
            return Ok(None);
        };
        if !matches!(url.scheme(), "http" | "https") {
            return Ok(None);
        }
        let host = Url::parse(BASE_URL)
            .ok()
            .and_then(|base| base.host_str().map(str::to_owned));
        if url.host_str().map(str::to_owned) != host {
            return Ok(None);
        }
        let segments: Vec<&str> = url.fragment().map_or_else(Vec::new, |fragment| {
            fragment
                .split('/')
                .filter(|part| !part.is_empty())
                .collect()
        });
        let Some(slug) = segments
            .get(1)
            .filter(|_| {
                segments
                    .first()
                    .is_some_and(|first| matches!(*first, "seri" | "oku"))
            })
            .map(|slug| (*slug).to_owned())
        else {
            return Ok(Some(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            }));
        };
        let mangas = self
            .fetch_series()
            .await?
            .iter()
            .find(|series| series.slug == slug)
            .map_or_else(Vec::new, |series| vec![series.to_smanga()]);
        Ok(Some(MangasPage {
            mangas,
            has_next_page: false,
        }))
    }
}

fn select_value(filters: &[FilterChange], position: i32, options: &[&str]) -> Option<String> {
    let state = filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    state
        .checked_sub(1)
        .and_then(|index| options.get(index))
        .map(|value| (*value).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_matches_the_extension() {
        let source = MikrokosmosFansub::new("tr", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.info().id, SOURCE_ID);
        assert_eq!(source.info().display_name, "Mikrokosmos Fansub (TR)");
    }

    #[test]
    fn select_states_skip_the_all_option() {
        assert_eq!(select_value(&[], 0, TYPES), None);
        let changes = vec![FilterChange {
            position: 0,
            select_state: Some(1),
            check_box_state: None,
            text_state: None,
            tri_state: None,
            group_change: None,
            sort_state: None,
        }];
        assert_eq!(select_value(&changes, 0, TYPES), Some("Manhwa".to_owned()));
        let changes = vec![FilterChange {
            position: 1,
            select_state: Some(2),
            check_box_state: None,
            text_state: None,
            tri_state: None,
            group_change: None,
            sort_state: None,
        }];
        assert_eq!(
            select_value(&changes, 1, STATUSES),
            Some("Tamamlandı".to_owned())
        );
    }
}
