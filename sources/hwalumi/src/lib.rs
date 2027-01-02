mod date;
mod html;
mod parse;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::doc_base_url;
use crate::parse::{
    manga_slug, parse_chapters, parse_details, parse_genres, parse_manga_list, parse_pages,
};
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const FILTER_HINT: &str = "Tap 'Reset' to load filters";

pub struct Hwalumi {
    config: Site,
    info: SourceInfo,
    net: Net,
    now: Clock,
    genres: Mutex<Option<Vec<(String, String)>>>,
}

impl Hwalumi {
    #[must_use]
    pub fn new(config: Site, net: Net, now: Clock) -> Self {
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
            net,
            now,
            genres: Mutex::new(None),
        }
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.config.base_url)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))
    }

    fn manga_url(&self, raw_url: &str) -> Result<String, SourceError> {
        let slug = manga_slug(&self.config.base_url, raw_url)?;
        Ok(format!("{}/comic/{slug}", self.config.base_url))
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.config.base_url, chapter.url)
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_update(&self, manga: SManga) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(self.manga_url(&manga.url)?).await?;
        let details = parse_details(&manga, &doc, &base)?;
        let chapters = parse_chapters(&doc, &base, (self.now)())?;
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if !matches!(segments.first().copied(), Some("comic" | "komik")) {
            return Ok(None);
        }
        let Some(slug) = segments
            .get(1)
            .copied()
            .filter(|slug| !slug.trim().is_empty())
        else {
            return Ok(None);
        };
        let manga = SManga {
            url: slug.to_owned(),
            title: Some(slug.to_owned()),
            ..SManga::default()
        };
        Ok(Some(self.fetch_update(manga).await?.manga))
    }

    fn cached_genres(&self) -> Option<Vec<(String, String)>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_genres(&self) -> Result<Vec<(String, String)>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(genres);
        }
        let (doc, _) = self
            .get_doc(format!("{}/browse", self.config.base_url))
            .await?;
        let genres = parse_genres(&doc)?;
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Ok(genres)
    }

    fn selected_genres(&self, filters: &[FilterChange]) -> String {
        let Some(genres) = self.cached_genres() else {
            return String::new();
        };
        let mut checked = vec![false; genres.len()];
        for change in filters {
            if change.position == 3
                && let Some(inner) = change.group_change.as_deref()
                && let Ok(pos) = usize::try_from(inner.position)
                && let Some(slot) = checked.get_mut(pos)
                && let Some(state) = inner.check_box_state
            {
                *slot = state;
            }
        }
        genres
            .iter()
            .zip(checked)
            .filter_map(|((_, id), is_checked)| is_checked.then_some(id.as_str()))
            .collect::<Vec<_>>()
            .join(",")
    }

    fn search_url(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<Url, SourceError> {
        let sort_state = select_state(filters, 0);
        let status_state = select_state(filters, 1);
        let type_state = select_state(filters, 2);

        let sort_value = match sort_state {
            1 => "popular",
            2 => "rating",
            3 => "az",
            _ => "latest",
        };
        let status_value = match status_state {
            1 => "ongoing",
            2 => "completed",
            3 => "hiatus",
            _ => "",
        };
        let type_value = match type_state {
            1 => "manga",
            2 => "manhwa",
            3 => "manhua",
            _ => "",
        };
        let genre_value = self.selected_genres(filters);

        let mut url = self.base()?;
        url.set_path("/browse");
        {
            let mut pairs = url.query_pairs_mut();
            if !query.trim().is_empty() {
                pairs.append_pair("q", query);
            }
            pairs.append_pair("sort", sort_value);
            if !status_value.is_empty() {
                pairs.append_pair("status", status_value);
            }
            if !type_value.is_empty() {
                pairs.append_pair("type", type_value);
            }
            if !genre_value.is_empty() {
                pairs.append_pair("genre", &genre_value);
            }
            pairs.append_pair("lang", "id");
            pairs.append_pair("page", &page.to_string());
        }
        Ok(url)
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

fn select_state(filters: &[FilterChange], position: i32) -> i32 {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .unwrap_or(0)
}

fn absolute_url(query: &str) -> Option<Url> {
    let url = Url::parse(query).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn base_filters() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Urutkan".to_owned(),
            values: vec![
                "Terbaru".to_owned(),
                "Populer".to_owned(),
                "Rating".to_owned(),
                "A - Z".to_owned(),
            ],
            default: 0,
        },
        Filter::Select {
            name: "Status".to_owned(),
            values: vec![
                "Semua".to_owned(),
                "Ongoing".to_owned(),
                "Completed".to_owned(),
                "Hiatus".to_owned(),
            ],
            default: 0,
        },
        Filter::Select {
            name: "Tipe".to_owned(),
            values: vec![
                "Semua".to_owned(),
                "Manga".to_owned(),
                "Manhwa".to_owned(),
                "Manhua".to_owned(),
            ],
            default: 0,
        },
    ]
}

#[async_trait]
impl Source for Hwalumi {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{}/all-series?sort=popular&lang=id&page={page}",
            self.config.base_url
        );
        let (doc, base) = self.get_doc(url).await?;
        parse_manga_list(&doc, &base, &self.config.base_url, page)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{}/all-series?sort=latest&lang=id&page={page}",
            self.config.base_url
        );
        let (doc, base) = self.get_doc(url).await?;
        parse_manga_list(&doc, &base, &self.config.base_url, page)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = absolute_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        let url = self.search_url(page, query, filters)?;
        let (doc, base) = self.get_doc(url.to_string()).await?;
        parse_manga_list(&doc, &base, &self.config.base_url, page)
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut filters = base_filters();
        if let Some(genres) = self.cached_genres() {
            if !genres.is_empty() {
                filters.push(Filter::Group {
                    name: "Genre".to_owned(),
                    filters: genres
                        .into_iter()
                        .map(|(name, _)| Filter::CheckBox {
                            name,
                            default: false,
                        })
                        .collect(),
                });
            }
            return Ok(filters);
        }
        let _preload = self.load_genres().await;
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
        Ok(filters)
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
        let fetched = self.fetch_update(manga.clone()).await?;
        Ok(MangaUpdate {
            manga: if fetch_details { fetched.manga } else { manga },
            chapters: if fetch_chapters {
                fetched.chapters
            } else {
                chapters
            },
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|item| self.manga_url(&item.url)).transpose()?;
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(self.chapter_url(chapter)).await?;
        parse_pages(&doc, &base)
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

    #[test]
    fn search_url_encodes_filters_in_order() -> Result<(), SourceError> {
        let net = Net::Tape("unused".into());
        let clock: Clock = Arc::new(|| 0);
        let source = Hwalumi::new(
            sites::site("hwago").map_err(SourceError::Other)?,
            net,
            clock,
        );
        let changes = vec![
            FilterChange {
                position: 0,
                select_state: Some(1),
                ..FilterChange::default()
            },
            FilterChange {
                position: 1,
                select_state: Some(2),
                ..FilterChange::default()
            },
            FilterChange {
                position: 2,
                select_state: Some(3),
                ..FilterChange::default()
            },
        ];
        assert_eq!(
            source.search_url(2, "love", &changes)?.as_str(),
            "https://01.hwago.com/browse?q=love&sort=popular&status=completed&type=manhua&lang=id&page=2"
        );
        Ok(())
    }
}
