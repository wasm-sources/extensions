mod html;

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
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector, script_data, strip_domain};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangatik.com";
const SOURCE_ID: i64 = 7_080_835_850_401_649_994;
const JAKARTA_OFFSET_SECS: i32 = 7 * 3600;

const STATUSES: &[(&str, i32)] = &[("مستمر", 1), ("مكتمل", 2), ("متوقف", 6)];

#[derive(Deserialize)]
struct ImageObject {
    #[serde(default)]
    url: Option<String>,
}

#[derive(Deserialize)]
struct Author {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
struct MangaJsonLd {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    image: Option<ImageObject>,
    #[serde(default)]
    genre: Option<Vec<String>>,
    #[serde(default)]
    author: Option<Author>,
}

pub struct MangaTik {
    info: SourceInfo,
    net: Net,
}

impl MangaTik {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MangaTik".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("MangaTik ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn list_url(path: &str, pairs: &[(&str, &str)], page: i32) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}{path}"))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        {
            let mut query = url.query_pairs_mut();
            for (name, value) in pairs {
                query.append_pair(name, value);
            }
            query.append_pair("page", &page.to_string());
        }
        Ok(url.into())
    }

    fn parse_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
        let card_sel = parse_selector("article.manga-card")?;
        let title_sel = parse_selector(".manga-title > a")?;
        let poster_sel = parse_selector("img.manga-poster")?;
        let button_sel = parse_selector("a.btn")?;
        let mut mangas = Vec::new();
        for card in doc.select(&card_sel) {
            let link = card
                .select(&title_sel)
                .next()
                .ok_or_else(|| SourceError::Other("missing manga title link".to_owned()))?;
            let thumbnail_url = card.select(&poster_sel).next().map(|img| {
                let data_src = abs_url(base, img, "data-src");
                if data_src.is_empty() {
                    abs_url(base, img, "src")
                } else {
                    data_src
                }
            });
            mangas.push(SManga {
                url: strip_domain(&abs_url(base, link, "href")),
                title: Some(jsoup_text(link)),
                artist: None,
                author: None,
                description: None,
                genre: None,
                status: 0,
                thumbnail_url,
                update_strategy: UpdateStrategy::AlwaysUpdate,
                initialized: false,
                memo: Map::new(),
                ..Default::default()
            });
        }
        let has_next_page = doc.select(&button_sel).any(|button| {
            jsoup_text(button).contains("التالي")
                && button
                    .attr("href")
                    .is_some_and(|href| href.starts_with("?page="))
        });
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
        let card_sel = parse_selector("a.chapter-item-card")?;
        let span_sel = parse_selector("span")?;
        let mut chapters = Vec::new();
        for card in doc.select(&card_sel) {
            let number_text = card.attr("data-chapter").unwrap_or("");
            let spans: Vec<String> = card.select(&span_sel).map(jsoup_text).collect();
            let name = spans
                .iter()
                .find(|span| span.starts_with("الفصل"))
                .cloned()
                .unwrap_or_else(|| format!("الفصل {number_text}"));
            chapters.push(SChapter {
                url: strip_domain(&abs_url(base, card, "href")),
                name,
                chapter_number: number_text.parse::<f32>().unwrap_or(-1.0),
                scanlator: None,
                date_upload: spans.last().map_or(0, |date| parse_date(date)),
                memo: Map::new(),
                ..Default::default()
            });
        }
        Ok(chapters)
    }
}

fn parse_ld_json(doc: &Html) -> Result<MangaJsonLd, SourceError> {
    let script_sel = parse_selector("script[type=\"application/ld+json\"]")?;
    let data = doc
        .select(&script_sel)
        .next()
        .map(script_data)
        .ok_or_else(|| SourceError::Other("Unable to find manga data".to_owned()))?;
    serde_json::from_str(&data)
        .map_err(|error| SourceError::Other(format!("Unable to find manga data: {error}")))
}

#[must_use]
pub fn parse_date(date: &str) -> i64 {
    let Ok(naive) = NaiveDate::parse_from_str(date.trim(), "%Y-%m-%d") else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(JAKARTA_OFFSET_SECS) else {
        return 0;
    };
    naive
        .and_hms_opt(0, 0, 0)
        .and_then(|time| offset.from_local_datetime(&time).earliest())
        .map_or(0, |stamp| stamp.timestamp_millis())
}

#[async_trait]
impl Source for MangaTik {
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::list_url("/manga", &[("sort", "views")], page)?;
        let (doc, base) = self.get_doc(url).await?;
        Self::parse_list(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::list_url("/latest", &[], page)?;
        let (doc, base) = self.get_doc(url).await?;
        Self::parse_list(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(result) = self.url_search(query).await? {
            return Ok(result);
        }
        let url = Self::list_url("/manga", &[("q", query)], page)?;
        let (doc, base) = self.get_doc(url).await?;
        Self::parse_list(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
        let mut details = Self::manga_details(&doc)?;
        details.url = manga.url;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        let image_sel = parse_selector("img.webtoon-image")?;
        Ok(doc
            .select(&image_sel)
            .enumerate()
            .map(|(index, img)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, img, "src")),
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

impl MangaTik {
    fn manga_details(doc: &Html) -> Result<SManga, SourceError> {
        let parsed = parse_ld_json(doc)?;
        let badge_sel = parse_selector("span.badge")?;
        let status = doc
            .select(&badge_sel)
            .find_map(|badge| {
                let text = jsoup_text(badge);
                STATUSES
                    .iter()
                    .find(|(label, _)| *label == text)
                    .map(|(_, value)| *value)
            })
            .unwrap_or(0);
        Ok(SManga {
            url: String::new(),
            title: Some(parsed.name),
            artist: None,
            author: parsed.author.and_then(|author| {
                author.name.filter(|name| {
                    !name.is_empty()
                        && !name.eq_ignore_ascii_case("unknown")
                        && !name.eq_ignore_ascii_case("updating")
                })
            }),
            description: parsed.description,
            genre: parsed.genre.map(|genres| genres.join(", ")),
            status,
            thumbnail_url: parsed.image.and_then(|image| image.url),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            memo: Map::new(),
            ..Default::default()
        })
    }

    async fn url_search(&self, query: &str) -> Result<Option<MangasPage>, SourceError> {
        let Ok(url) = Url::parse(query) else {
            return Ok(None);
        };
        if !matches!(url.scheme(), "http" | "https") {
            return Ok(None);
        }
        let Some(slug) = url
            .path_segments()
            .into_iter()
            .flatten()
            .nth(1)
            .filter(|slug| !slug.is_empty())
            .map(str::to_owned)
        else {
            return Ok(Some(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            }));
        };
        let (doc, _base) = self.get_doc(format!("{BASE_URL}/manga/{slug}")).await?;
        let mut manga = Self::manga_details(&doc)?;
        manga.url = format!("/manga/{slug}");
        Ok(Some(MangasPage {
            mangas: vec![manga],
            has_next_page: false,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_matches_the_extension() {
        let source = MangaTik::new("ar", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.info().id, SOURCE_ID);
        assert_eq!(source.info().display_name, "MangaTik (AR)");
        assert!(source.info().supports_latest);
    }

    #[test]
    fn dates_are_the_start_of_the_day_in_jakarta() {
        assert_eq!(parse_date("2026-09-22"), 1_790_010_000_000);
        assert_eq!(parse_date("2026-09-22 "), 1_790_010_000_000);
        assert_eq!(parse_date("22/09/2026"), 0);
        assert_eq!(parse_date(""), 0);
    }

    #[test]
    fn list_urls_keep_the_query_order() {
        assert_eq!(
            MangaTik::list_url("/manga", &[("sort", "views")], 2).unwrap(),
            "https://mangatik.com/manga?sort=views&page=2"
        );
        assert_eq!(
            MangaTik::list_url("/latest", &[], 1).unwrap(),
            "https://mangatik.com/latest?page=1"
        );
        assert_eq!(
            MangaTik::list_url("/manga", &[("q", "love")], 1).unwrap(),
            "https://mangatik.com/manga?q=love&page=1"
        );
    }
}
