mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::NaiveDate;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{Html, Selector};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

use crate::html::{abs_url, jsoup_text, own_text, parse_selector, strip_domain};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://sunsetscans.com.tr";
const SOURCE_ID: i64 = 6_406_690_174_131_145_499;
const JAKARTA_OFFSET_MS: i64 = 7 * 60 * 60 * 1000;
const UNKNOWN_STATUS: i32 = 0;
const ONGOING_STATUS: i32 = 1;
const COMPLETED_STATUS: i32 = 2;
const VIP_ERROR: &str = "This is a VIP chapter (Erken Erişim).";

const MONTHS: &[&str] = &[
    "Oca", "Şub", "Mar", "Nis", "May", "Haz", "Tem", "Ağu", "Eyl", "Eki", "Kas", "Ara",
];

static NONCE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"sunsetGlobalData\s*=\s*\{[^}]*nonce:\s*"([a-z0-9]+)""#).ok());

#[derive(Deserialize)]
struct CatalogResponse {
    #[serde(default)]
    success: bool,
    #[serde(default)]
    data: Option<CatalogData>,
}

#[derive(Deserialize, Default)]
struct CatalogData {
    #[serde(default)]
    html: String,
    #[serde(default)]
    has_more: bool,
}

#[derive(Deserialize, Default)]
struct SearchResult {
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    thumbnail: Option<String>,
}

pub struct SunsetManga {
    info: SourceInfo,
    net: Net,
    nonce: Mutex<Option<String>>,
}

impl SunsetManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Sunset Manga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Sunset Manga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            nonce: Mutex::new(None),
        }
    }

    fn base_url() -> Result<Url, SourceError> {
        Url::parse(BASE_URL).map_err(|error| SourceError::Other(format!("invalid url: {error}")))
    }

    fn ajax_url() -> String {
        format!("{BASE_URL}/wp-admin/admin-ajax.php")
    }

    async fn nonce(&self) -> Result<String, SourceError> {
        if let Ok(guard) = self.nonce.lock()
            && let Some(nonce) = guard.as_ref()
        {
            return Ok(nonce.clone());
        }
        let response = self
            .net
            .send(Request::get(Self::base_url()?.as_str()))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let script_selector = parse_selector("script")?;
        let data = doc
            .select(&script_selector)
            .map(|script| script.text().collect::<String>())
            .find(|data| data.contains("sunsetGlobalData"))
            .unwrap_or_default();
        let nonce = NONCE_RE
            .as_ref()
            .and_then(|regex| regex.captures(&data))
            .and_then(|captures| captures.get(1))
            .map(|found| found.as_str().to_owned())
            .ok_or_else(|| SourceError::Other("Nonce not found".to_owned()))?;
        if let Ok(mut guard) = self.nonce.lock() {
            *guard = Some(nonce.clone());
        }
        Ok(nonce)
    }

    async fn post_form(&self, pairs: &[(&str, String)], xhr: bool) -> Result<Vec<u8>, SourceError> {
        let body = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs.iter().map(|(key, value)| (*key, value.as_str())))
            .finish();
        let mut request = Request::post(Self::ajax_url(), body.into_bytes())
            .header("Content-Type", "application/x-www-form-urlencoded");
        if xhr {
            request = request.header("X-Requested-With", "XMLHttpRequest");
        }
        Ok(self.net.send(request).await?.success()?.body)
    }

    async fn catalog(&self, page: i32, sort: &str) -> Result<MangasPage, SourceError> {
        let filters = format!(
            "{{\"search\":\"\",\"genres\":[],\"type\":\"\",\"status\":\"\",\"sort\":\"{sort}\",\"page\":{page}}}"
        );
        let nonce = self.nonce().await?;
        let pairs = [
            ("action", "load_manga_catalog".to_owned()),
            ("filters", filters),
            ("nonce", nonce),
        ];
        let body = self.post_form(&pairs, false).await?;
        let response: CatalogResponse = parse_json(&body)?;
        let Some(data) = response.data.filter(|_| response.success) else {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        };
        let fragment = Html::parse_fragment(&data.html);
        let base = Self::base_url()?;
        let card_selector = parse_selector("div.group.relative > a[href*=\"/manga/\"]")?;
        let mangas = fragment
            .select(&card_selector)
            .filter_map(|card| parse_card(card, &base))
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: data.has_more,
        })
    }
}

fn parse_json<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, SourceError> {
    let text = String::from_utf8_lossy(body);
    serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|error| SourceError::Other(format!("json: {error}")))
}

fn parse_card(card: scraper::ElementRef<'_>, base: &Url) -> Option<SManga> {
    let images = Selector::parse("img").ok()?;
    let image = card.select(&images).next()?;
    let title = image.attr("alt").map(str::to_owned)?;
    if title.trim().is_empty() {
        return None;
    }
    Some(SManga {
        url: strip_domain(&abs_url(base, card, "href")),
        title: Some(title),
        thumbnail_url: Some(abs_url(base, image, "src")),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: UNKNOWN_STATUS,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

fn contains_own(doc: &Html, needle: &str) -> bool {
    let Ok(selector) = Selector::parse("*") else {
        return false;
    };
    let needle = needle.to_lowercase();
    doc.select(&selector)
        .any(|element| own_text(element).to_lowercase().contains(&needle))
}

fn parse_status(href: Option<&str>) -> i32 {
    href.and_then(|href| Url::parse(href).ok())
        .and_then(|url| {
            url.query_pairs()
                .find(|(key, _)| key == "status")
                .map(|(_, value)| value.into_owned())
        })
        .map_or(UNKNOWN_STATUS, |status| match status.as_str() {
            "ongoing" => ONGOING_STATUS,
            "finished" => COMPLETED_STATUS,
            _ => UNKNOWN_STATUS,
        })
}

fn parse_date(text: &str) -> i64 {
    let mut parts = text.split_whitespace();
    let (Some(day), Some(month), Some(year)) = (parts.next(), parts.next(), parts.next()) else {
        return 0;
    };
    let Ok(day) = day.parse::<u32>() else {
        return 0;
    };
    let Some(month) = MONTHS
        .iter()
        .position(|name| *name == month)
        .and_then(|index| u32::try_from(index + 1).ok())
    else {
        return 0;
    };
    let Ok(year) = year.parse::<i32>() else {
        return 0;
    };
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map_or(0, |date| {
            date.and_utc().timestamp_millis() - JAKARTA_OFFSET_MS
        })
}

fn details(doc: &Html, manga: &SManga) -> Result<SManga, SourceError> {
    let title_selector = parse_selector("h1.manga-title")?;
    let image_selector = parse_selector("meta[property=\"og:image\"]")?;
    let desc_selector = parse_selector("meta[name=\"description\"]")?;
    let genre_selector = parse_selector("a[role=\"listitem\"][href*=\"/tur/\"]")?;
    let status_selector = parse_selector("a[aria-label*=\"durumundaki\"]")?;
    let genres: Vec<String> = doc.select(&genre_selector).map(jsoup_text).collect();
    Ok(SManga {
        url: manga.url.clone(),
        title: doc
            .select(&title_selector)
            .next()
            .map(jsoup_text)
            .or_else(|| manga.title.clone()),
        thumbnail_url: doc
            .select(&image_selector)
            .next()
            .and_then(|meta| meta.attr("content").map(str::to_owned)),
        artist: None,
        author: None,
        description: doc
            .select(&desc_selector)
            .next()
            .and_then(|meta| meta.attr("content").map(str::to_owned)),
        genre: Some(genres.join(", ")),
        status: parse_status(
            doc.select(&status_selector)
                .next()
                .and_then(|status| status.attr("href")),
        ),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let item_selector = parse_selector("#chapters-container .chapter-item")?;
    let link_selector = parse_selector("a[href]")?;
    let title_selector = parse_selector(".chapter-title")?;
    let date_selector = parse_selector(".chapter-date span")?;
    let mut chapters = Vec::new();
    for item in doc.select(&item_selector) {
        let Some(anchor) = item.select(&link_selector).next() else {
            continue;
        };
        let Some(name) = item
            .select(&title_selector)
            .next()
            .map(jsoup_text)
            .filter(|name| !name.trim().is_empty())
        else {
            continue;
        };
        let date = item
            .select(&date_selector)
            .next()
            .map(jsoup_text)
            .map_or(0, |text| parse_date(&text));
        chapters.push(SChapter {
            url: strip_domain(anchor.attr("href").unwrap_or_default()),
            name,
            chapter_number: -1.0,
            scanlator: None,
            date_upload: date,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

#[async_trait]
impl Source for SunsetManga {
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
        self.catalog(page, "rating").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.catalog(page, "latest").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if query.trim().is_empty() {
            return self.catalog(page, "latest").await;
        }
        if page > 1 {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let nonce = self.nonce().await?;
        let pairs = [
            ("action", "manga_search".to_owned()),
            ("search_term", query.to_owned()),
            ("nonce", nonce),
        ];
        let body = self.post_form(&pairs, true).await?;
        let results: Vec<SearchResult> = parse_json(&body)?;
        let base = Self::base_url()?;
        let mangas = results
            .into_iter()
            .filter(|result| !result.title.trim().is_empty())
            .map(|result| {
                let url = Url::parse(&result.url).or_else(|_| base.join(&result.url));
                SManga {
                    url: url.map_or_else(|_| result.url.clone(), |url| strip_domain(url.as_str())),
                    title: Some(result.title),
                    thumbnail_url: result.thumbnail,
                    artist: None,
                    author: None,
                    description: None,
                    genre: None,
                    status: UNKNOWN_STATUS,
                    update_strategy: UpdateStrategy::AlwaysUpdate,
                    initialized: false,
                    memo: Map::new(),
                    ..Default::default()
                }
            })
            .collect();
        Ok(MangasPage {
            mangas,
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
        let response = self
            .net
            .send(Request::get(
                Url::parse(&format!("{BASE_URL}{}", manga.url))
                    .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?,
            ))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        Ok(MangaUpdate {
            manga: details(&doc, &manga)?,
            chapters: chapters(&doc)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = Url::parse(&format!("{BASE_URL}{}", chapter.url))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let selector = parse_selector(".protected-image-container[data-token]")?;
        let pages: Vec<Page> = doc
            .select(&selector)
            .filter(|element| {
                element
                    .attr("data-token")
                    .is_some_and(|token| !token.trim().is_empty())
            })
            .enumerate()
            .map(|(index, element)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: element.attr("data-token").map(str::to_owned),
                music_key: None,
            })
            .collect();
        if pages.is_empty() && contains_own(&doc, "Erken Erişim") {
            return Err(SourceError::Other(VIP_ERROR.to_owned()));
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let token = self.image_url(page).await?;
        let body = form_urlencoded::Serializer::new(String::new())
            .append_pair("action", "get_protected_image")
            .append_pair("token", &token)
            .finish();
        let fetched = self
            .net
            .send(Request::post(Self::ajax_url(), body.into_bytes()).header("Origin", BASE_URL))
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
    fn parses_turkish_dates_at_midnight_jakarta() {
        assert_eq!(parse_date("6 Ara 2026"), 1_796_490_000_000);
        assert_eq!(parse_date("1 Oca 2025"), 1_735_664_400_000);
        assert_eq!(parse_date("nope"), 0);
    }

    #[test]
    fn reads_the_status_from_the_filter_href() {
        assert_eq!(
            parse_status(Some(
                "https://sunsetscans.com.tr/?s&post_type=manga&status=ongoing"
            )),
            ONGOING_STATUS
        );
        assert_eq!(
            parse_status(Some("https://x/?status=finished")),
            COMPLETED_STATUS
        );
        assert_eq!(parse_status(None), UNKNOWN_STATUS);
    }
}
