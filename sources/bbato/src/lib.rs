#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod dto;
mod filters;
mod html;
mod query;
mod settings;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Datelike, TimeZone, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::ChapterListResponse;
use crate::filters::{
    GENRES, STATUSES, TYPES, checked_values, filter_list, length_value, sort_value,
};
use crate::html::{abs_attr, base_url, image_url, jsoup_text, parse, selector, without_domain};
use crate::query::query_encode;
use crate::settings::Settings;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const NAME: &str = "Bbato";
const BASE_URL: &str = "https://bato1.co.uk";
const SOURCE_ID: i64 = 1_678_128_543_826_757_763;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const ON_HIATUS: i32 = 6;
const CANCELLED: i32 = 5;

pub struct Bbato {
    info: SourceInfo,
    net: Net,
    now: Clock,
    settings: Settings,
}

impl Bbato {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            settings: Settings::new(BASE_URL),
        }
    }

    fn current_year(&self) -> i32 {
        let now_ms = (self.now)();
        Utc.timestamp_millis_opt(now_ms)
            .single()
            .map_or(2026, |date| date.year())
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = parse(&response.text());
        let base = base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    fn parse_mangas_page(&self, doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
        let cards = selector(".mt-updates-grid .mt-card")?;
        let cover = selector("a.mt-card-cover")?;
        let title = selector(".mt-card-title")?;
        let img = selector("img")?;
        let next = selector(".pagination a[rel=next]")?;
        let mut mangas = Vec::new();
        let base_url = self.settings.base_url();
        for card in doc.select(&cards) {
            let Some(link) = card.select(&cover).next() else {
                continue;
            };
            let Some(title_el) = card.select(&title).next() else {
                return Err(SourceError::Other("Missing title".to_owned()));
            };
            mangas.push(SManga {
                url: without_domain(&base_url, &abs_attr(base, link, "href")),
                title: Some(jsoup_text(title_el)),
                thumbnail_url: link.select(&img).next().and_then(|el| image_url(base, el)),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next).next().is_some(),
        })
    }

    async fn chapter_list(&self, slug: &str) -> Result<ChapterListResponse, SourceError> {
        let url = format!(
            "{}/get-chapter-list?slug={}",
            self.settings.base_url(),
            query_encode(slug)
        );
        let request = Request::get(url).header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?.success()?;
        dto::parse(&response.text())
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.settings.base_url(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.settings.base_url(), chapter.url)
    }

    async fn details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let (doc, base) = self.get_document(self.manga_url(manga)).await?;
        let title_sel = selector("h1[itemprop=name]")?;
        let author_sel = selector(".mt-author-line a")?;
        let synopsis_sel = selector("#synopsisModal p")?;
        let fallback_synopsis_sel = selector(".mt-comic-synopsis p")?;
        let genre_sel = selector(".mt-comic-badges a, .mt-hero-genres a")?;
        let status_sel = selector(".mt-status-tag")?;
        let poster_sel = selector(".mt-comic-poster img")?;
        let title = doc
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("Missing title".to_owned()))?;
        let author = doc
            .select(&author_sel)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", ");
        let description = doc
            .select(&synopsis_sel)
            .next()
            .or_else(|| doc.select(&fallback_synopsis_sel).next())
            .map(jsoup_text);
        let genre = doc
            .select(&genre_sel)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", ");
        let status = doc
            .select(&status_sel)
            .next()
            .map(|el| to_status(&jsoup_text(el)));
        Ok(SManga {
            url: manga.url.clone(),
            title: Some(title),
            author: Some(author),
            description,
            genre: Some(genre),
            status: status.unwrap_or(0),
            thumbnail_url: doc
                .select(&poster_sel)
                .next()
                .and_then(|el| image_url(&base, el)),
            ..SManga::default()
        })
    }
}

fn to_status(text: &str) -> i32 {
    match text.trim().to_lowercase().as_str() {
        "ongoing" | "releasing" => ONGOING,
        "completed" => COMPLETED,
        "on hiatus" | "on_hiatus" => ON_HIATUS,
        "discontinued" | "cancelled" => CANCELLED,
        _ => 0,
    }
}

#[async_trait]
impl Source for Bbato {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list(self.current_year()))
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.settings.preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.settings.set(position, value);
        Ok(self.settings.preferences())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_document(format!("{}/home", self.settings.base_url()))
            .await?;
        let items = selector("#most-viewed .mt-rank-item")?;
        let title_sel = selector(".mt-rank-title")?;
        let img = selector("img")?;
        let base_url = self.settings.base_url();
        let mangas = doc
            .select(&items)
            .map(|item| SManga {
                url: without_domain(&base_url, &abs_attr(&base, item, "href")),
                title: item.select(&title_sel).next().map(jsoup_text),
                thumbnail_url: item.select(&img).next().and_then(|el| image_url(&base, el)),
                ..SManga::default()
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let path = if page == 1 {
            "/updated".to_owned()
        } else {
            format!("/updated/page/{page}")
        };
        let (doc, base) = self
            .get_document(format!("{}{path}", self.settings.base_url()))
            .await?;
        self.parse_mangas_page(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut params: Vec<(String, String)> = vec![("keyword".to_owned(), query.to_owned())];
        if page > 1 {
            params.push(("page".to_owned(), page.to_string()));
        }
        for value in checked_values(filters, 0, TYPES) {
            params.push(("type[]".to_owned(), value));
        }
        for value in checked_values(filters, 1, GENRES) {
            params.push(("genre[]".to_owned(), value));
        }
        for value in checked_values(filters, 2, STATUSES) {
            params.push(("status[]".to_owned(), value));
        }
        let years = crate::filters::year_values(self.current_year());
        let years: Vec<(&str, &str)> = years
            .iter()
            .map(|(label, value)| (label.as_str(), value.as_str()))
            .collect();
        for value in checked_values(filters, 3, &years) {
            params.push(("year[]".to_owned(), value));
        }
        let length = length_value(filters);
        if !length.is_empty() {
            params.push(("minchap".to_owned(), length));
        }
        params.push(("sort".to_owned(), sort_value(filters)));
        let mut url = format!("{}/filter", self.settings.base_url());
        let mut first = true;
        for (name, value) in &params {
            url.push(if first { '?' } else { '&' });
            first = false;
            url.push_str(name);
            url.push('=');
            url.push_str(&query_encode(value));
        }
        let (doc, base) = self.get_document(url).await?;
        self.parse_mangas_page(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let details = if fetch_details {
            let mut resolved = self.details(&manga).await?;
            resolved.initialized = true;
            resolved
        } else {
            manga
        };
        let chapter_list = if fetch_chapters {
            let slug = details
                .url
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_owned();
            self.chapter_list(&slug).await?.into_schapters(&slug)
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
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
        let (doc, base) = self.get_document(self.chapter_url(chapter)).await?;
        let images = selector(".pages .page:not(.notice-page) img")?;
        let pages = doc
            .select(&images)
            .enumerate()
            .filter_map(|(index, img)| {
                image_url(&base, img).map(|url| Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(url),
                    music_key: None,
                })
            })
            .collect();
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("page has no image url".to_owned()))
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
    fn maps_status_labels() {
        assert_eq!(to_status("Ongoing"), ONGOING);
        assert_eq!(to_status(" Completed "), COMPLETED);
        assert_eq!(to_status("On Hiatus"), ON_HIATUS);
        assert_eq!(to_status("Cancelled"), CANCELLED);
        assert_eq!(to_status("Unknown"), 0);
    }
}
