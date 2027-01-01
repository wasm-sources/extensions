mod html;
mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, jsoup_text, own_text, parse_selector};
use crate::markdown::element_to_markdown;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mavo.takekuma.jp";
const SOURCE_ID: i64 = 3_771_944_966_169_823_557;
const TOKYO_OFFSET_SECONDS: i32 = 9 * 3600;

pub struct DennoMavo {
    info: SourceInfo,
    net: Net,
}

impl DennoMavo {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let display_name = format!("電脳マヴォ ({})", lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "電脳マヴォ".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name,
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    fn parse_title_cards(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
        let card_sel = parse_selector("a[href^=\"title.php\"]")?;
        let title_sel = parse_selector("p.mangatitle")?;
        let author_sel = parse_selector("p.authors")?;
        let img_sel = parse_selector("img")?;
        let mut mangas = Vec::new();
        for card in doc.select(&card_sel) {
            let Some(heading) = card.select(&title_sel).next() else {
                continue;
            };
            let id = query_parameter(&abs_url(base, card, "href"), "title")
                .ok_or_else(|| SourceError::Other("missing title id".to_owned()))?;
            let author = card.select(&author_sel).next().map(jsoup_text);
            mangas.push(SManga {
                url: id,
                title: Some(jsoup_text(heading)),
                artist: None,
                author: author.as_deref().and_then(to_authors),
                description: None,
                genre: None,
                status: 0,
                thumbnail_url: card
                    .select(&img_sel)
                    .next()
                    .map(|img| abs_url(base, img, "src"))
                    .filter(|url| !url.is_empty()),
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: Map::new(),
                ..Default::default()
            });
        }
        Ok(mangas)
    }

    fn parse_details(doc: &Html, base: &Url, id: &str) -> Result<SManga, SourceError> {
        let menu_sel = parse_selector("#menu span")?;
        let strong_sel = parse_selector("strong")?;
        let description_sel = parse_selector("div.description")?;
        let logo_sel = parse_selector("h2 > img")?;
        let header = doc
            .select(&menu_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing title header".to_owned()))?;
        let title = header
            .select(&strong_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing title name".to_owned()))?;
        let description = doc
            .select(&description_sel)
            .next()
            .map(|el| element_to_markdown(el, base))
            .filter(|description| !description.is_empty());
        Ok(SManga {
            url: id.to_owned(),
            title: Some(title),
            artist: None,
            author: to_authors(&own_text(header)),
            description,
            genre: None,
            status: 0,
            thumbnail_url: doc
                .select(&logo_sel)
                .next()
                .map(|img| abs_url(base, img, "src"))
                .filter(|url| !url.is_empty()),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        })
    }

    fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
        let chapter_sel = parse_selector("#title ul.manga > a[href^=\"viewer.php\"]")?;
        let title_sel = parse_selector("p.mangatitle")?;
        let date_sel = parse_selector("p.up-date")?;
        let mut chapters = Vec::new();
        for episode in doc.select(&chapter_sel) {
            let id = query_parameter(&abs_url(base, episode, "href"), "id")
                .ok_or_else(|| SourceError::Other("missing chapter id".to_owned()))?;
            let name = episode
                .select(&title_sel)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
            let date = episode
                .select(&date_sel)
                .next()
                .map(jsoup_text)
                .map(|text| {
                    let raw = text
                        .split_once('：')
                        .map_or(text.as_str(), |(_, date)| date);
                    parse_date(raw)
                });
            chapters.push(SChapter {
                url: id,
                name,
                date_upload: date.unwrap_or(0),
                chapter_number: -1.0,
                scanlator: None,
                memo: Map::new(),
                ..Default::default()
            });
        }
        Ok(chapters)
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let id = match url
            .path_segments()
            .and_then(|mut segments| segments.next_back())
        {
            Some("title.php") => query_parameter(url.as_str(), "title"),
            Some("viewer.php" | "pcviewer.php") => {
                let viewer_id = query_parameter(url.as_str(), "id")
                    .ok_or_else(|| SourceError::Other("missing viewer id".to_owned()))?;
                let (doc, viewer_base) = self
                    .get_doc(format!("{BASE_URL}/viewer.php?id={viewer_id}"))
                    .await?;
                let link_sel = parse_selector("#menu a[href^=\"title.php\"]")?;
                doc.select(&link_sel)
                    .next()
                    .map(|link| abs_url(&viewer_base, link, "href"))
                    .and_then(|href| query_parameter(&href, "title"))
            }
            _ => None,
        };
        let Some(id) = id else {
            return Ok(None);
        };
        let (doc, page_base) = self
            .get_doc(format!("{BASE_URL}/title.php?title={id}"))
            .await?;
        let strong_sel = parse_selector("#menu strong")?;
        if doc.select(&strong_sel).next().is_none() {
            return Ok(None);
        }
        let mut manga = Self::parse_details(&doc, &page_base, &id)?;
        manga.initialized = true;
        Ok(Some(manga))
    }

    async fn fetch_page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self
            .get_doc(format!("{BASE_URL}/viewer.php?id={}", chapter.url))
            .await?;
        let sel = parse_selector("div.page img.img-responsive")?;
        Ok(doc
            .select(&sel)
            .enumerate()
            .map(|(index, img)| {
                let lazy = abs_url(&base, img, "data-original");
                let image_url = if lazy.is_empty() {
                    abs_url(&base, img, "src")
                } else {
                    lazy
                };
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url),
                    music_key: None,
                }
            })
            .collect())
    }
}

fn query_parameter(raw: &str, key: &str) -> Option<String> {
    Url::parse(raw)
        .ok()?
        .query_pairs()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.into_owned())
}

fn to_authors(raw: &str) -> Option<String> {
    let joined = raw
        .split('×')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

fn parse_date(raw: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d") else {
        return 0;
    };
    FixedOffset::east_opt(TOKYO_OFFSET_SECONDS)
        .and_then(|zone| {
            date.and_hms_opt(0, 0, 0)
                .and_then(|naive| zone.from_local_datetime(&naive).earliest())
        })
        .map_or(0, |dt| dt.timestamp_millis())
}

#[async_trait]
impl Source for DennoMavo {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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
        let (doc, base) = self.get_doc(format!("{BASE_URL}/all-list.php")).await?;
        Ok(MangasPage {
            mangas: Self::parse_title_cards(&doc, &base)?,
            has_next_page: false,
        })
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
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = self.get_manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let mut url = Url::parse(&format!("{BASE_URL}/search.php"))
            .map_err(|error| SourceError::Other(format!("invalid search url: {error}")))?;
        url.query_pairs_mut().append_pair("keywords", query);
        let (doc, base) = self.get_doc(url.to_string()).await?;
        Ok(MangasPage {
            mangas: Self::parse_title_cards(&doc, &base)?,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self
            .get_doc(format!("{BASE_URL}/title.php?title={}", manga.url))
            .await?;
        let mut details = Self::parse_details(&doc, &base, &manga.url)?;
        details.initialized = true;
        let chapters = Self::parse_chapters(&doc, &base)?;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}/title.php?title={}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/viewer.php?id={}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.fetch_page_list(chapter).await
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))?;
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
    use scraper::Selector;

    #[test]
    fn authors_split_on_the_multiplication_sign() {
        assert_eq!(
            to_authors("森達也 × 伊原達矢").as_deref(),
            Some("森達也, 伊原達矢")
        );
        assert_eq!(to_authors("TEST2").as_deref(), Some("TEST2"));
        assert_eq!(to_authors("   ").as_deref(), None);
    }

    #[test]
    fn parses_date_in_tokyo_time() {
        let first = parse_date("2020-1-7");
        let second = parse_date("2020-1-8");
        assert_ne!(first, 0);
        assert_eq!(second - first, 86_400_000);
        assert_eq!(parse_date(""), 0);
    }

    #[test]
    fn reads_query_parameters_from_absolute_urls() {
        assert_eq!(
            query_parameter("https://mavo.takekuma.jp/title.php?title=124", "title").as_deref(),
            Some("124")
        );
        assert_eq!(query_parameter("title.php", "title"), None);
    }

    #[test]
    fn converts_description_html_to_markdown() {
        let doc = Html::parse_document(
            r#"<div class="description">Hello <strong>world</strong><br/>second line</div>"#,
        );
        let sel = Selector::parse("div.description").expect("selector");
        let el = doc.select(&sel).next().expect("description");
        let base = Url::parse(BASE_URL).expect("base");
        assert_eq!(
            element_to_markdown(el, &base),
            "Hello **world**\nsecond line"
        );
    }
}
