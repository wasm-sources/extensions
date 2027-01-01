mod dto;
mod filters;
mod html;
mod markdown;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{NaiveDate, TimeZone, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

use crate::dto::{AjaxResponse, ImagesDto, ReaderConfig, TokenDto};
use crate::html::{
    abs_url, attr_url, doc_base_url, joined_text, jsoup_text, selector, strip_domain,
};
use crate::markdown::{escape_markdown, to_markdown};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://peach-bl.com";
const SOURCE_ID: i64 = 1_091_157_818_486_681_267;

pub struct PeachBL {
    info: SourceInfo,
    net: Net,
}

fn parse_date(text: Option<&str>) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    let mut parts = text.trim().split('.');
    let (Some(year), Some(day), Some(month)) = (parts.next(), parts.next(), parts.next()) else {
        return 0;
    };
    let (Ok(year), Ok(day), Ok(month)) = (
        year.parse::<i32>(),
        day.parse::<u32>(),
        month.parse::<u32>(),
    ) else {
        return 0;
    };
    let Some(date) = NaiveDate::from_ymd_opt(year, month, day) else {
        return 0;
    };
    let Some(start) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Utc.from_utc_datetime(&start).timestamp_millis()
}

fn list_url(page: i32, pairs: &[(String, String)]) -> String {
    let path = if page > 1 {
        format!("{BASE_URL}/webtoon/page/{page}/")
    } else {
        format!("{BASE_URL}/webtoon/")
    };
    let query = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(
            pairs
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_str())),
        )
        .finish();
    format!("{path}?{query}")
}

fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let cards = selector("div.webtoon-card")?;
    let cover_links = selector("a.cover-link")?;
    let titles = selector(".title-text")?;
    let covers = selector("img.cover-image")?;
    let mut mangas = Vec::new();
    for card in doc.select(&cards) {
        let link = card
            .select(&cover_links)
            .next()
            .ok_or_else(|| SourceError::Other("missing cover link".to_owned()))?;
        let title = card
            .select(&titles)
            .next()
            .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
        let thumbnail_url = card
            .select(&covers)
            .next()
            .and_then(|cover| attr_url(base, cover, "src"));
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(title)),
            thumbnail_url,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc
            .select(&selector(".rf-pagination a.next")?)
            .next()
            .is_some(),
    })
}

fn detail_rows(doc: &Html) -> Result<HashMap<String, ElementRef<'_>>, SourceError> {
    let rows = selector(".wt-detail-row")?;
    let keys = selector(".wt-detail-key")?;
    let values = selector(".wt-detail-val")?;
    let mut details = HashMap::new();
    for row in doc.select(&rows) {
        let Some(key) = row.select(&keys).next() else {
            continue;
        };
        let Some(value) = row.select(&values).next() else {
            continue;
        };
        details.insert(jsoup_text(key), value);
    }
    Ok(details)
}

fn description(doc: &Html, base: &Url) -> Result<Option<String>, SourceError> {
    let mut sections = Vec::new();
    if let Some(synopsis) = doc.select(&selector(".wt-synopsis-body")?).next() {
        let text = to_markdown(synopsis, base);
        if !text.trim().is_empty() {
            sections.push(text);
        }
    }
    if let Some(alternatives) = doc
        .select(&selector(".wt-alt[data-full]")?)
        .next()
        .and_then(|element| element.attr("data-full"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        sections.push(format!(
            "**{}:** {}",
            escape_markdown("أسماء أخرى"),
            escape_markdown(alternatives)
        ));
    }
    let text = sections.join("\n\n");
    Ok(if text.trim().is_empty() {
        None
    } else {
        Some(text)
    })
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title = doc
        .select(&selector("h1.wt-title")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let thumbnail_url = doc
        .select(&selector("img[fifulocal-featured]")?)
        .next()
        .and_then(|image| attr_url(base, image, "src"));
    let details = detail_rows(doc)?;
    let links = selector("a")?;
    let genre = details
        .get("التصنيفات")
        .map(|value| joined_text(value.select(&links)));
    let artist = details.get("الرسّام").map(|value| jsoup_text(*value));
    let author = details.get("الكاتب").map(|value| jsoup_text(*value));
    let status = details.get("الحالة").map_or(0, |value| {
        match jsoup_text(*value).to_lowercase().as_str() {
            "ongoing" => 1,
            "completed" => 2,
            "stopped" => 3,
            _ => 0,
        }
    });
    Ok(SManga {
        title: Some(jsoup_text(title)),
        thumbnail_url,
        alt_titles: doc
            .select(&selector(".wt-alt[data-full]")?)
            .next()
            .and_then(|el| el.attr("data-full"))
            .map(str::to_owned)
            .into_iter()
            .collect(),
        genres: genre
            .as_deref()
            .map_or_else(Vec::new, |s| s.split(", ").map(str::to_owned).collect()),
        genre,
        artist,
        author,
        status,
        description: description(doc, base)?,
        ..SManga::default()
    })
}

fn reader_config(html: &str) -> Option<&str> {
    let marker = "RAWI_IMG = {";
    let start = html.find(marker)? + "RAWI_IMG = ".len();
    let end = html[start..].find("};")? + start + 1;
    Some(&html[start..end])
}

fn chapter_list(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let links = selector("ul.chapter-list a.chapter-link")?;
    let numbers = selector(".chapter-number")?;
    let types = selector(".chapter-type")?;
    let dates = selector(".chapter-date")?;
    let mut chapters = Vec::new();
    for link in doc.select(&links) {
        let number = link
            .select(&numbers)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter number".to_owned()))?;
        let mut name = jsoup_text(number);
        if let Some(kind) = link.select(&types).next() {
            name.push_str(" (");
            name.push_str(&jsoup_text(kind));
            name.push(')');
        }
        let date_upload = link
            .select(&dates)
            .next()
            .map_or(0, |date| parse_date(Some(&jsoup_text(date))));
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name,
            date_upload,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

impl PeachBL {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Peach BL".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Peach BL ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url, Response), SourceError> {
        let encoded = Url::parse(&url).map_or_else(|_| url.clone(), |parsed| parsed.to_string());
        let response = self.net.send(Request::get(encoded)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base, response))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn post_form(
        &self,
        url: String,
        referer: &str,
        pairs: &[(&str, String)],
    ) -> Result<String, SourceError> {
        let body = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs.iter().map(|(key, value)| (*key, value.as_str())))
            .finish();
        let request = Request::post(url, body.into_bytes())
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Referer", referer)
            .header("X-Requested-With", "XMLHttpRequest");
        Ok(self.net.send(request).await?.success()?.text())
    }

    async fn token(
        &self,
        config: &ReaderConfig,
        chapter_url: &str,
    ) -> Result<TokenDto, SourceError> {
        let body = self
            .post_form(
                format!("{}?action=rawi_ch_token", config.ajax),
                chapter_url,
                &[
                    ("action", "rawi_ch_token".to_owned()),
                    ("chapter_id", config.cid.to_string()),
                ],
            )
            .await?;
        let response: AjaxResponse<TokenDto> = serde_json::from_str(&body)
            .map_err(|error| SourceError::Other(format!("token: {error}")))?;
        Ok(response.data)
    }
}

#[async_trait]
impl Source for PeachBL {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filter_list())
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let pairs = vec![("sort".to_owned(), "most_viewed".to_owned())];
        let (doc, base, _) = self.get_document(list_url(page, &pairs)).await?;
        parse_manga_list(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let pairs = vec![("sort".to_owned(), "latest_chapter".to_owned())];
        let (doc, base, _) = self.get_document(list_url(page, &pairs)).await?;
        parse_manga_list(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let pairs = filters::search_pairs(query, filters);
        let (doc, base, _) = self.get_document(list_url(page, &pairs)).await?;
        parse_manga_list(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base, _) = self.get_document(Self::manga_url(&manga)).await?;
        let chapters = chapter_list(&doc, &base)?;
        let mut details = parse_details(&doc, &base)?;
        details.url.clone_from(&manga.url);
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
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = Self::chapter_url(chapter);
        let config_html = {
            let (doc, _, _) = self.get_document(chapter_url.clone()).await?;
            doc.select(&selector("script")?)
                .map(|script| script.text().collect::<String>())
                .find(|text| text.contains("RAWI_IMG"))
                .ok_or_else(|| SourceError::Other("missing reader config".to_owned()))?
        };
        let config: ReaderConfig = serde_json::from_str(
            reader_config(&config_html)
                .ok_or_else(|| SourceError::Other("invalid reader config".to_owned()))?,
        )
        .map_err(|error| SourceError::Other(format!("reader config: {error}")))?;

        let token = self.token(&config, &chapter_url).await?;
        let body = self
            .post_form(
                format!("{}?action=rawi_ch_images", config.ajax),
                &chapter_url,
                &[
                    ("action", "rawi_ch_images".to_owned()),
                    ("chapter_id", config.cid.to_string()),
                    ("exp", token.exp.to_string()),
                    ("t", token.t),
                    ("refresh", "0".to_owned()),
                ],
            )
            .await?;
        let images: AjaxResponse<ImagesDto> = serde_json::from_str(&body)
            .map_err(|error| SourceError::Other(format!("images: {error}")))?;
        if !images.success {
            if images.data.code.as_deref() == Some("locked") {
                return Ok(Vec::new());
            }
            return Err(SourceError::Other(
                images.data.message.or(images.data.code).unwrap_or_default(),
            ));
        }
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let mut pages = Vec::with_capacity(images.data.urls.len());
        for (index, image) in images.data.urls.iter().enumerate() {
            let url = base.join(image).map_err(|error| {
                SourceError::Other(format!("invalid image url {image}: {error}"))
            })?;
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url.to_string()),
                music_key: None,
            });
        }
        Ok(pages)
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
        let fetched = self
            .net
            .send(Request::get(url))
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
            .send(Request::get(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_use_the_year_day_month_pattern() {
        assert_eq!(parse_date(Some("2025.31.05")), 1_748_649_600_000);
        assert_eq!(parse_date(Some("2025.31.13")), 0);
        assert_eq!(parse_date(None), 0);
    }

    #[test]
    fn list_urls_follow_the_page_layout() {
        let pairs = vec![("sort".to_owned(), "most_viewed".to_owned())];
        assert_eq!(
            list_url(1, &pairs),
            "https://peach-bl.com/webtoon/?sort=most_viewed"
        );
        assert_eq!(
            list_url(2, &pairs),
            "https://peach-bl.com/webtoon/page/2/?sort=most_viewed"
        );
    }

    #[test]
    fn list_urls_encode_the_search_query() {
        let pairs = vec![
            ("sort".to_owned(), "most_viewed".to_owned()),
            ("q".to_owned(), "love".to_owned()),
            ("type[]".to_owned(), "manga".to_owned()),
        ];
        assert_eq!(
            list_url(1, &pairs),
            "https://peach-bl.com/webtoon/?sort=most_viewed&q=love&type%5B%5D=manga"
        );
    }

    #[test]
    fn reader_config_stops_at_the_first_object_end() {
        let html = "/* RAWI_IMG = null */ const RAWI_IMG = {\"ajax\":\"https://x/y\",\"cid\":12};";
        assert_eq!(
            reader_config(html),
            Some("{\"ajax\":\"https://x/y\",\"cid\":12}")
        );
    }
}
