#[cfg(target_arch = "wasm32")]
mod wasm;

mod filters;
mod html;
mod query;
mod settings;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;

use crate::filters::filter_list;
use crate::html::{
    abs_attr, base_url, elements_text, first_child_matching, following_small, jsoup_text, parse,
    selector, without_domain,
};
use crate::settings::Settings;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const NAME: &str = "Team X";
const BASE_URL: &str = "https://fareeqx.com";
const SOURCE_ID: i64 = 4_110_737_012_647_435_874;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const ON_HIATUS: i32 = 6;

pub struct TeamX {
    info: SourceInfo,
    net: Net,
    settings: Settings,
    _now: Clock,
}

impl TeamX {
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
            settings: Settings::new(BASE_URL),
            _now: now,
        }
    }

    async fn get_document(&self, url: String) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(parse(&response.text()))
    }

    fn page_number(page: i32) -> String {
        if page > 1 {
            format!("?page={page}")
        } else {
            String::new()
        }
    }

    fn parse_popular(&self, doc: &Html, base: &url::Url) -> Result<MangasPage, SourceError> {
        let entries = selector("div.listupd div.bsx")?;
        let link = selector("a")?;
        let image = selector("img")?;
        let next = selector("a[rel=next]")?;
        let base_url = self.settings.base_url();
        let mut mangas = Vec::new();
        for entry in doc.select(&entries) {
            let Some(link) = entry.select(&link).next() else {
                continue;
            };
            mangas.push(SManga {
                title: link.attr("title").map(str::to_owned),
                url: without_domain(&base_url, &abs_attr(base, link, "href")),
                thumbnail_url: entry.select(&image).next().map(|img| {
                    let data_src = abs_attr(base, img, "data-src");
                    if data_src.is_empty() {
                        abs_attr(base, img, "src")
                    } else {
                        data_src
                    }
                }),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next).next().is_some(),
        })
    }

    fn parse_chapters(
        doc: &Html,
        base: &url::Url,
        base_url: &str,
    ) -> Result<Vec<SChapter>, SourceError> {
        let cards = selector("div.chapter-card")?;
        let locked = selector("span.locked")?;
        let title = selector("div.chapter-info div.chapter-title")?;
        let link = selector("a")?;
        let mut chapters = Vec::new();
        for card in doc.select(&cards) {
            if card.select(&locked).next().is_some() {
                continue;
            }
            let number = card.attr("data-number").unwrap_or_default();
            let chapter_title = card.select(&title).next().map(jsoup_text);
            let invalid = [
                number.to_owned(),
                format!("الفصل {number}"),
                format!("الفصل رقم {number}"),
            ];
            let mut name = format!("الفصل {number}");
            if let Some(chapter_title) = chapter_title
                && !chapter_title.is_empty()
                && !invalid.contains(&chapter_title)
            {
                name.push_str(" - ");
                name.push_str(&chapter_title);
            }
            name.push('\u{200F}');
            let date_upload = card
                .attr("data-date")
                .and_then(|value| value.trim().parse::<i64>().ok())
                .map_or(0, |seconds| seconds.saturating_mul(1000));
            let url = card.select(&link).next().map_or_else(String::new, |link| {
                without_domain(base_url, &abs_attr(base, link, "href"))
            });
            chapters.push(SChapter {
                url,
                name,
                date_upload,
                ..SChapter::default()
            });
        }
        Ok(chapters)
    }
}

fn to_status(text: Option<&str>) -> i32 {
    match text {
        Some("مستمرة" | "قادم قريبًا") => ONGOING,
        Some("مكتمل") => COMPLETED,
        Some("متوقف") => ON_HIATUS,
        _ => 0,
    }
}

impl TeamX {
    fn parse_details(doc: &Html, base: &url::Url) -> Result<SManga, SourceError> {
        let title_sel = selector("div.author-info-title h1")?;
        let title = doc
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("Missing title".to_owned()))?;
        let review = selector("div.review-content")?;
        let review_paragraph = selector("div.review-content p")?;
        let mut description = elements_text(doc.select(&review));
        if description.is_empty() {
            description = elements_text(doc.select(&review_paragraph));
        }
        let genre_sel = selector("div.review-author-info a")?;
        let genre = doc
            .select(&genre_sel)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", ");
        let poster = selector("div.text-right img")?;
        let status = first_child_matching(doc, ".full-list-info > small", "الحالة")
            .and_then(following_small);
        let author = first_child_matching(doc, ".full-list-info > small", "الرسام")
            .and_then(following_small)
            .filter(|name| name != "غير معروف");
        Ok(SManga {
            title: Some(title),
            description: Some(description),
            genre: Some(genre),
            thumbnail_url: doc
                .select(&poster)
                .next()
                .map(|img| abs_attr(base, img, "src")),
            status: to_status(status.as_deref()),
            author,
            ..SManga::default()
        })
    }
}

#[async_trait]
impl Source for TeamX {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{}/series/{}",
            self.settings.base_url(),
            Self::page_number(page)
        );
        let doc = self.get_document(url.clone()).await?;
        let base = base_url(&doc, &url)?;
        self.parse_popular(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}/{}", self.settings.base_url(), Self::page_number(page));
        let doc = self.get_document(url.clone()).await?;
        let base = base_url(&doc, &url)?;
        let boxes = selector("div.last-chapter div.box")?;
        let link_sel = selector("div.info a")?;
        let heading = selector("h3")?;
        let image = selector("div.imgu img")?;
        let next = selector("a[rel=next]")?;
        let base_url_str = self.settings.base_url();
        let mut mangas = Vec::new();
        for element in doc.select(&boxes) {
            let Some(link) = element.select(&link_sel).next() else {
                continue;
            };
            let title = link.select(&heading).next().map(jsoup_text);
            mangas.push(SManga {
                title,
                url: without_domain(&base_url_str, &abs_attr(&base, link, "href")),
                thumbnail_url: element
                    .select(&image)
                    .next()
                    .map(|img| abs_attr(&base, img, "src").replace("thumbnail_", "")),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next).next().is_some(),
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let base_url_str = self.settings.base_url();
        if !query.is_empty() {
            let mut url = format!(
                "{base_url_str}/search?keyword={}",
                crate::query::query_encode(query)
            );
            if page > 1 {
                url.push_str("&page=");
                url.push_str(&page.to_string());
            }
            let doc = self.get_document(url.clone()).await?;
            let base = base_url(&doc, &url)?;
            let cards = selector("div.tx-grid a.tx-card")?;
            let heading = selector("h3")?;
            let image = selector("img")?;
            let pager = selector(".tx-pager > a.tx-pager-btn:last-child")?;
            let mut mangas = Vec::new();
            for card in doc.select(&cards) {
                mangas.push(SManga {
                    title: card.select(&heading).next().map(jsoup_text),
                    thumbnail_url: card
                        .select(&image)
                        .next()
                        .map(|img| abs_attr(&base, img, "src").replace("thumbnail_", "")),
                    url: without_domain(&base_url_str, &abs_attr(&base, card, "href")),
                    ..SManga::default()
                });
            }
            return Ok(MangasPage {
                mangas,
                has_next_page: doc.select(&pager).next().is_some(),
            });
        }
        let url = format!("{base_url_str}/series?page={page}");
        let doc = self.get_document(url.clone()).await?;
        let base = base_url(&doc, &url)?;
        self.parse_popular(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{}{}", self.settings.base_url(), manga.url);
        let (details, mut all, last) = {
            let doc = self.get_document(url.clone()).await?;
            let base = base_url(&doc, &url)?;
            let mut details = Self::parse_details(&doc, &base)?;
            details.url.clone_from(&manga.url);
            details.initialized = true;
            if fetch_chapters {
                let base_url_str = self.settings.base_url();
                let parsed = Self::parse_chapters(&doc, &base, &base_url_str)?;
                (details, parsed, last_page(&doc)?)
            } else {
                (details, Vec::new(), 1)
            }
        };
        if fetch_chapters {
            let base_url_str = self.settings.base_url();
            for page in 2..=last {
                let page_url = format!("{url}?page={page}");
                let page_doc = self.get_document(page_url.clone()).await?;
                let page_base = base_url(&page_doc, &page_url)?;
                all.extend(Self::parse_chapters(&page_doc, &page_base, &base_url_str)?);
            }
        }
        Ok(MangaUpdate {
            manga: details,
            chapters: if fetch_chapters { all } else { chapters },
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.settings.base_url();
        let manga_url = manga.map(|manga| format!("{base}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{}{}", self.settings.base_url(), chapter.url);
        let doc = self.get_document(url.clone()).await?;
        let base = base_url(&doc, &url)?;
        let images = selector("div.image_list canvas[data-src], div.image_list img[src]")?;
        Ok(doc
            .select(&images)
            .enumerate()
            .map(|(index, element)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(if element.value().attr("src").is_some() {
                    abs_attr(&base, element, "src")
                } else {
                    abs_attr(&base, element, "data-src")
                }),
                music_key: None,
            })
            .collect())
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

fn last_page(doc: &Html) -> Result<i32, SourceError> {
    let links = selector("ul.pagination a.page-link")?;
    Ok(doc
        .select(&links)
        .filter_map(|link| jsoup_text(link).trim().parse::<i32>().ok())
        .max()
        .unwrap_or(1))
}

impl TeamX {
    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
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
    fn builds_the_popular_page_suffix() {
        assert_eq!(TeamX::page_number(1), "");
        assert_eq!(TeamX::page_number(2), "?page=2");
    }

    #[test]
    fn maps_status_labels() {
        assert_eq!(to_status(Some("مستمرة")), 1);
        assert_eq!(to_status(Some("مكتمل")), 2);
        assert_eq!(to_status(Some("متوقف")), 6);
        assert_eq!(to_status(Some("متروك")), 0);
        assert_eq!(to_status(None), 0);
    }
}
