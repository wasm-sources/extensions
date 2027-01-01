mod dto;
mod html;
mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone as _};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

use crate::dto::{SeriesDto, parse_series};
use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://ithinkilikeyou.net";
const SOURCE_ID: i64 = 8_934_072_178_713_434_939;
const SOURCE_NAME: &str = "I Think I Like You";
const SERIES_PATH: &str = "wp-json/wp/v2/series";
const FIELDS: &str = "id,slug,title,content,_links.wp:featuredmedia,_links.wp:term,_embedded";

pub struct IThinkILikeYou {
    info: SourceInfo,
    net: Net,
}

impl IThinkILikeYou {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn series_url(slug: Option<&str>) -> String {
        let mut serializer = form_urlencoded::Serializer::new(String::new());
        if let Some(slug) = slug {
            serializer.append_pair("slug", slug);
        }
        serializer.append_pair("per_page", "100");
        serializer.append_pair("_embed", "wp:featuredmedia,wp:term");
        serializer.append_pair("_fields", FIELDS);
        format!("{BASE_URL}/{SERIES_PATH}?{}", serializer.finish())
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn base() -> Result<Url, SourceError> {
        Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn get_series(&self, slug: Option<&str>) -> Result<Vec<SeriesDto>, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::series_url(slug)))
            .await?
            .success()?;
        parse_series(&response.body)
    }

    async fn mangas(&self, query: Option<&str>) -> Result<MangasPage, SourceError> {
        let base = Self::base()?;
        let wanted = query.map(|query| query.trim().to_lowercase());
        let mangas = self
            .get_series(None)
            .await?
            .iter()
            .filter(|series| {
                wanted
                    .as_ref()
                    .is_none_or(|wanted| series.name().to_lowercase().contains(wanted))
            })
            .map(|series| series.to_manga(&base))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn get_chapters(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = Vec::new();
        let mut page = Some(Self::manga_url(manga));
        while let Some(url) = page {
            let response = self.net.send(Request::get(url)).await?.success()?;
            let doc = Html::parse_document(&response.text());
            let base = doc_base_url(&response.url)?;
            chapters.extend(parse_chapters(&doc, &base)?);
            page = next_page(&doc, &base)?;
        }
        let total = chapters.len();
        for (index, chapter) in chapters.iter_mut().enumerate() {
            chapter.chapter_number = chapter_number(total - index);
        }
        Ok(chapters)
    }
}

fn next_page(doc: &Html, base: &Url) -> Result<Option<String>, SourceError> {
    let next_sel = parse_selector("nav.pagination a.next")?;
    Ok(doc
        .select(&next_sel)
        .next()
        .map(|link| abs_url(base, link, "href"))
        .filter(|url| !url.is_empty()))
}

fn chapter_number(number: usize) -> f32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "SChapter.chapter_number is f32 (ADR-010)"
    )]
    let value = number as f32;
    value
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = parse_selector("#comic-list li.comic")?;
    let link_sel = parse_selector("a[href]")?;
    let title_sel = parse_selector(".comic-title")?;
    let locked_sel = parse_selector("img[src*=lockedTn]")?;
    let date_sel = parse_selector(".comic-post-date")?;
    let mut chapters = Vec::new();
    for item in doc.select(&item_sel) {
        let Some(link) = item.select(&link_sel).next() else {
            continue;
        };
        let Ok(url) = Url::parse(&abs_url(base, link, "href")) else {
            continue;
        };
        let title = item
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing .comic-title".to_owned()))?;
        let name = if item.select(&locked_sel).next().is_some() {
            format!("🔒 {title}")
        } else {
            title
        };
        let date_upload = item
            .select(&date_sel)
            .next()
            .map_or(0, |date| parse_date(&jsoup_text(date)));
        chapters.push(SChapter {
            url: url.path().to_owned(),
            name,
            date_upload,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn parse_date(raw: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(raw, "%b %d, %Y") else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

#[async_trait]
impl Source for IThinkILikeYou {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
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
        self.mangas(None).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.mangas(Some(query)).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut details = if fetch_details {
            let slug = manga
                .url
                .trim_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_owned();
            let series = self.get_series(Some(&slug)).await?;
            let first = series
                .first()
                .ok_or_else(|| SourceError::Other("List is empty.".to_owned()))?;
            first.to_manga(&Self::base()?)
        } else {
            manga.clone()
        };
        let chapters = if fetch_chapters {
            self.get_chapters(&manga).await?
        } else {
            chapters
        };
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", chapter.url)))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&response.url)?;
        let image_sel = parse_selector("#spliced-comic img[class*=wp-image-]")?;
        Ok(doc
            .select(&image_sel)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "src")),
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self
            .net
            .send(Request::get(&url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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
    fn series_url_without_slug_starts_with_per_page() {
        assert_eq!(
            IThinkILikeYou::series_url(None),
            "https://ithinkilikeyou.net/wp-json/wp/v2/series?per_page=100&_embed=wp%3Afeaturedmedia%2Cwp%3Aterm&_fields=id%2Cslug%2Ctitle%2Ccontent%2C_links.wp%3Afeaturedmedia%2C_links.wp%3Aterm%2C_embedded"
        );
    }

    #[test]
    fn series_url_puts_the_slug_first() {
        assert_eq!(
            IThinkILikeYou::series_url(Some("puntos de presion")),
            "https://ithinkilikeyou.net/wp-json/wp/v2/series?slug=puntos+de+presion&per_page=100&_embed=wp%3Afeaturedmedia%2Cwp%3Aterm&_fields=id%2Cslug%2Ctitle%2Ccontent%2C_links.wp%3Afeaturedmedia%2C_links.wp%3Aterm%2C_embedded"
        );
    }

    #[test]
    fn dates_are_the_start_of_the_local_day() {
        let expected = Local
            .with_ymd_and_hms(2026, 12, 4, 0, 0, 0)
            .earliest()
            .unwrap()
            .timestamp_millis();
        assert_eq!(parse_date("Dec 04, 2026"), expected);
        assert_eq!(parse_date("nope"), 0);
        assert_eq!(parse_date("Dec 04, 2026 10:00"), 0);
    }
}
