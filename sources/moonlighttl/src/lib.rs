mod dto;
mod html;
mod i18n;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::form_urlencoded;

use crate::dto::{ResponseDto, SeriesDto};
use crate::html::{doc_base_url, extract_post_form, parse_pages};
use crate::i18n::Strings;
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const SERIES_PATH: &str = "/ver";

pub struct MoonlightTl {
    config: Site,
    info: SourceInfo,
    intl: &'static Strings,
    net: Net,
}

impl MoonlightTl {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let intl = i18n::for_lang(&config.lang);
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: false,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self {
            config,
            info,
            intl,
            net,
        }
    }

    fn has_quirk(&self, quirk: Quirk) -> bool {
        self.config.quirks.contains(&quirk)
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.config.base_url, manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.config.base_url, chapter.url)
    }

    async fn get_json<T: DeserializeOwned>(&self, url: String) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid json: {error}")))
    }

    async fn get_comics(&self) -> Result<Vec<SeriesDto>, SourceError> {
        let url = format!("{}/api/comics", self.config.base_url);
        let response: ResponseDto<Vec<SeriesDto>> = self.get_json(url).await?;
        Ok(response
            .response
            .into_iter()
            .filter(|series| !series.is_novel())
            .collect())
    }

    fn apply_filters(
        &self,
        comics: Vec<SeriesDto>,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut filtered = if query.trim().is_empty() {
            comics
        } else {
            if query.chars().count() < 2 {
                return Err(SourceError::Other(self.intl.search_length_error.to_owned()));
            }
            let needle = query.to_lowercase();
            comics
                .into_iter()
                .filter(|series| {
                    series.name.to_lowercase().contains(&needle)
                        || series
                            .alternative_name
                            .as_deref()
                            .is_some_and(|alt| alt.to_lowercase().contains(&needle))
                })
                .collect()
        };

        let status = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            .unwrap_or(0);
        if status != 0 {
            filtered.retain(|series| series.status == Some(status));
        }

        let sort_state = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.sort_state.as_ref());
        let sort_index = sort_state.map_or(2, |state| state.index);
        let ascending = sort_state.is_some_and(|state| state.ascending);

        match sort_index {
            0 => filtered.sort_by(|a, b| a.name.cmp(&b.name)),
            1 => filtered.sort_by_key(SeriesDto::views),
            2 => filtered.sort_by(|a, b| a.last_chapter_date.cmp(&b.last_chapter_date)),
            3 => filtered.sort_by(|a, b| a.created_at.cmp(&b.created_at)),
            _ => {}
        }
        if !ascending {
            filtered.reverse();
        }

        let mangas = filtered
            .iter()
            .map(|series| series.to_smanga(SERIES_PATH))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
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
impl Source for MoonlightTl {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mut comics = self.get_comics().await?;
        comics.sort_by_key(|series| std::cmp::Reverse(series.monthly_views()));
        let mangas = comics
            .iter()
            .map(|series| series.to_smanga(SERIES_PATH))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}/api/lastUpdates", self.config.base_url);
        let response: ResponseDto<Vec<SeriesDto>> = self.get_json(url).await?;
        let mangas = response
            .response
            .into_iter()
            .filter(|series| !series.is_novel())
            .map(|series| series.to_smanga(SERIES_PATH))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let comics = self.get_comics().await?;
        self.apply_filters(comics, query, filters)
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Sort {
                name: self.intl.sort_by.to_owned(),
                values: vec![
                    self.intl.sort_name.to_owned(),
                    self.intl.sort_views.to_owned(),
                    self.intl.sort_updated.to_owned(),
                    self.intl.sort_created.to_owned(),
                ],
                default: Some(SortSelection {
                    index: 2,
                    ascending: false,
                }),
            },
            Filter::Select {
                name: self.intl.status.to_owned(),
                values: vec![
                    self.intl.status_all.to_owned(),
                    self.intl.status_ongoing.to_owned(),
                    self.intl.status_hiatus.to_owned(),
                    self.intl.status_dropped.to_owned(),
                    self.intl.status_completed.to_owned(),
                ],
                default: 0,
            },
        ])
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga.url.rsplit('/').next().unwrap_or(&manga.url);
        let url = format!("{}/api/showProject/{slug}", self.config.base_url);
        let response: ResponseDto<SeriesDto> = self.get_json(url).await?;
        let series = response.response;
        let details = series.to_smanga_details(manga.url, self.intl);
        let chapters = series
            .chapters
            .iter()
            .map(|chapter| chapter.to_schapter(SERIES_PATH, &series.slug, self.intl))
            .collect();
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
        let manga_url = manga.map(|manga| self.manga_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(self.chapter_url(chapter)))
            .await?
            .success()?;
        let block_img_pages = self.has_quirk(Quirk::BlockImgPages);
        let form = if block_img_pages {
            None
        } else {
            let doc = Html::parse_document(&response.text());
            extract_post_form(&doc)?
        };
        let final_response = if let Some(form) = form {
            let body: String = form_urlencoded::Serializer::new(String::new())
                .extend_pairs(form.fields.iter().map(|(k, v)| (k.as_str(), v.as_str())))
                .finish();
            let request = Request::post(form.action, body.into_bytes())
                .header("Content-Type", "application/x-www-form-urlencoded")
                .header("Referer", response.url);
            self.net.send(request).await?.success()?
        } else {
            response
        };
        let doc = Html::parse_document(&final_response.text());
        let base = doc_base_url(&doc, &final_response.url)?;
        parse_pages(&doc, &base, block_img_pages)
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

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_source() -> MoonlightTl {
        let site = sites::site("lectorasteria").unwrap();
        MoonlightTl::new(site, Net::Tape("unused".into()), Arc::new(|| 0))
    }

    #[test]
    fn rejects_single_char_search_query() {
        let source = test_source();
        let error = source.apply_filters(Vec::new(), "a", &[]).unwrap_err();
        assert_eq!(
            error.to_string(),
            "La b\u{FFFD}squeda debe tener al menos 2 caracteres"
        );
    }

    #[test]
    fn filters_by_status_and_sorts_by_name() -> Result<(), SourceError> {
        let source = test_source();
        let comics: Vec<SeriesDto> = serde_json::from_str(
            r#"[
                {"name": "Beta", "slug": "beta", "state_id": 1},
                {"name": "Alpha", "slug": "alpha", "state_id": 1},
                {"name": "Gamma", "slug": "gamma", "state_id": 4}
            ]"#,
        )
        .map_err(|error| SourceError::Other(error.to_string()))?;
        let filters = vec![
            FilterChange {
                position: 0,
                sort_state: Some(SortSelection {
                    index: 0,
                    ascending: true,
                }),
                ..FilterChange::default()
            },
            FilterChange {
                position: 1,
                select_state: Some(1),
                ..FilterChange::default()
            },
        ];
        let page = source.apply_filters(comics, "", &filters)?;
        let titles: Vec<_> = page
            .mangas
            .iter()
            .filter_map(|m| m.title.as_deref())
            .collect();
        assert_eq!(titles, vec!["Alpha", "Beta"]);
        Ok(())
    }
}
