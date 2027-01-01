mod filters;
mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::GENRES;
use crate::html::{
    abs_url, base_url_of, cred_value, jsoup_text, parse_selector, strip_domain,
    substring_after_containing,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://kuramanga.com";
const SOURCE_ID: i64 = 7_076_475_127_850_729_187;
const PAGE_SIZE: i64 = 18;
const STATUSES: [&str; 6] = [
    "All",
    "Ongoing",
    "Completed",
    "Hiatus",
    "On Hold",
    "Canceled",
];

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(default)]
    data: Vec<MangaDto>,
    #[serde(default)]
    total: i64,
}

#[derive(Deserialize)]
struct MangaDto {
    title: String,
    #[serde(default)]
    thumb: Option<String>,
    #[serde(rename = "cover_image_url", default)]
    cover_image_url: Option<String>,
    #[serde(rename = "normalized_title")]
    normalized_title: String,
}

impl MangaDto {
    fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/{}", self.normalized_title),
            title: Some(self.title.clone()),
            thumbnail_url: self.thumb.clone().or_else(|| self.cover_image_url.clone()),
            ..SManga::default()
        }
    }
}

pub struct KuraManga {
    info: SourceInfo,
    net: Net,
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(text) = raw else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%b %d, %Y") else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn parse_status(text: Option<&str>) -> i32 {
    match text.map(str::trim).map(str::to_lowercase).as_deref() {
        Some("ongoing" | "upcoming") => 1,
        Some("completed") => 2,
        Some("on_hold" | "on hold" | "hiatus") => 6,
        Some("canceled" | "cancelled") => 5,
        _ => 0,
    }
}

impl KuraManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let display_name = format!("KuraManga ({})", lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "KuraManga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name,
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = base_url_of(&response.url)?;
        Ok((Html::parse_document(&response.text()), base))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn search_url(page: i32, query: &str, filters: &[FilterChange]) -> Result<String, SourceError> {
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        url.set_path("/search");
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("ajax", "1");
            pairs.append_pair("page", &page.to_string());
            if !query.trim().is_empty() {
                pairs.append_pair("name", query);
            }
            if let Some(genres) = checked_genres(filters) {
                pairs.append_pair("genre", &genres);
            }
            let status = status_change(filters);
            if status != 0 {
                let label = usize::try_from(status)
                    .ok()
                    .and_then(|index| STATUSES.get(index))
                    .copied()
                    .unwrap_or("All");
                pairs.append_pair("status", &label.replace(' ', "_").to_lowercase());
            }
            if adult_change(filters) == Some(false) {
                pairs.append_pair("adult", "0");
            }
        }
        Ok(url.into())
    }
}

fn status_change(filters: &[FilterChange]) -> i32 {
    filters
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .unwrap_or(0)
}

fn adult_change(filters: &[FilterChange]) -> Option<bool> {
    filters
        .iter()
        .find(|change| change.position == 1)
        .and_then(|change| change.check_box_state)
}

fn checked_genres(filters: &[FilterChange]) -> Option<String> {
    let mut state = vec![false; GENRES.len()];
    for change in filters.iter().filter(|change| change.position == 2) {
        let inner = change.group_change.as_deref()?;
        if let (Ok(index), Some(checked)) = (usize::try_from(inner.position), inner.check_box_state)
            && let Some(slot) = state.get_mut(index)
        {
            *slot = checked;
        }
    }
    let selected: Vec<&str> = GENRES
        .iter()
        .copied()
        .zip(state)
        .filter_map(|(genre, checked)| checked.then_some(genre))
        .collect();
    (!selected.is_empty()).then(|| selected.join(","))
}

fn parse_manga_details(doc: &Html, path: &str) -> Result<SManga, SourceError> {
    let title_selector = parse_selector("h1.manga-title")?;
    let title = doc
        .select(&title_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;

    let summary = doc
        .select(&parse_selector(".summary-inner")?)
        .next()
        .or_else(|| doc.select(&parse_selector(".mp-synopsis").ok()?).next());
    let description = summary.map(jsoup_text);

    let story_and_art = cred_value(doc, "Story & Art")?.or(cred_value(doc, "Author & Artist")?);
    let author = cred_value(doc, "Author")?
        .or(cred_value(doc, "Story")?)
        .or_else(|| story_and_art.clone())
        .or(substring_after_containing(
            doc,
            ".meta-grid div",
            "Author:",
            "Author:",
        )?);
    let artist = cred_value(doc, "Artist")?
        .or(cred_value(doc, "Art")?)
        .or_else(|| story_and_art.clone())
        .or(substring_after_containing(
            doc,
            ".meta-grid div",
            "Artist:",
            "Artist:",
        )?);

    let genre_selector = parse_selector(".genre-list a.genre-chip")?;
    let mut genres = Vec::new();
    for genre in doc.select(&genre_selector) {
        genres.push(jsoup_text(genre));
    }

    let status = doc
        .select(&parse_selector(".mp-status")?)
        .next()
        .map(jsoup_text)
        .or(substring_after_containing(
            doc,
            ".meta-grid div",
            "Status:",
            "Status:",
        )?);

    let thumbnail_url = doc
        .select(&parse_selector("meta[property='og:image']")?)
        .next()
        .and_then(|meta| meta.attr("content"))
        .map(str::to_owned);

    Ok(SManga {
        url: path.to_owned(),
        title: Some(jsoup_text(title)),
        description,
        author,
        artist,
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        status: parse_status(status.as_deref()),
        thumbnail_url,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let row_selector = parse_selector(".chapter-list .chapter-item")?;
    let link_selector = parse_selector("a")?;
    let time_selector = parse_selector("time")?;
    let mut chapters = Vec::new();
    for row in doc.select(&row_selector) {
        let Some(link) = row.select(&link_selector).next() else {
            continue;
        };
        let name = jsoup_text(link);
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let href = abs_url(&base, link, "href");
        let date_upload = row
            .select(&time_selector)
            .next()
            .map(jsoup_text)
            .as_deref()
            .map_or(0, |text| parse_date(Some(text)));
        chapters.push(SChapter {
            url: strip_domain(&href),
            name,
            date_upload,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

#[async_trait]
impl Source for KuraManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUSES.iter().map(|status| (*status).to_owned()).collect(),
                default: 0,
            },
            Filter::CheckBox {
                name: "Include Adult Content".to_owned(),
                default: true,
            },
            Filter::Group {
                name: "Genres".to_owned(),
                filters: GENRES
                    .iter()
                    .map(|genre| Filter::CheckBox {
                        name: (*genre).to_owned(),
                        default: false,
                    })
                    .collect(),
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
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/")).await?;
        let card_selector = parse_selector("a.sp-card")?;
        let title_selector = parse_selector(".sp-cap h3")?;
        let image_selector = parse_selector("img")?;
        let section_selector = parse_selector("section")?;
        let heading_selector = parse_selector("h2")?;
        let mut mangas = Vec::new();
        for section in doc.select(&section_selector) {
            let popular = section
                .select(&heading_selector)
                .any(|heading| jsoup_text(heading).to_lowercase().contains("popular"));
            if !popular {
                continue;
            }
            for card in section.select(&card_selector) {
                let Some(title) = card.select(&title_selector).next() else {
                    continue;
                };
                let Some(href) = card.attr("href") else {
                    continue;
                };
                mangas.push(SManga {
                    url: format!("/{}", href.trim_start_matches('/')),
                    title: Some(jsoup_text(title)),
                    thumbnail_url: card
                        .select(&image_selector)
                        .next()
                        .map(|image| abs_url(&base, image, "src"))
                        .filter(|url| !url.is_empty()),
                    ..SManga::default()
                });
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = if page > 1 {
            format!("{BASE_URL}/?page={page}")
        } else {
            format!("{BASE_URL}/")
        };
        let (doc, base) = self.get_doc(&url).await?;
        let row_selector = parse_selector(".update-list .update-row")?;
        let link_selector = parse_selector("a.update-series-link")?;
        let image_selector = parse_selector("img")?;
        let mut mangas: Vec<SManga> = Vec::new();
        for row in doc.select(&row_selector) {
            let Some(link) = row.select(&link_selector).next() else {
                continue;
            };
            let href = abs_url(&base, link, "href");
            if href.is_empty() {
                continue;
            }
            let url = strip_domain(&href);
            if mangas.iter().any(|manga| manga.url == url) {
                continue;
            }
            mangas.push(SManga {
                url,
                title: Some(jsoup_text(link)),
                thumbnail_url: row
                    .select(&image_selector)
                    .next()
                    .map(|image| abs_url(&base, image, "src"))
                    .filter(|url| !url.is_empty()),
                ..SManga::default()
            });
        }
        let next_selector = parse_selector("a[data-lu-next]")?;
        let has_next_page = doc.select(&next_selector).any(|link| {
            !link
                .value()
                .has_class("is-disabled", scraper::CaseSensitivity::CaseSensitive)
        });
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = Self::search_url(page, query, filters)?;
        let request = Request::get(url).header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?.success()?;
        let parsed: SearchResponse = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("invalid search json: {error}")))?;
        let count = i64::try_from(parsed.data.len()).unwrap_or(i64::MAX);
        let total = parsed.total;
        let mangas = parsed.data.iter().map(MangaDto::to_smanga).collect();
        let has_next_page =
            count == PAGE_SIZE && (total == 0 || i64::from(page) * PAGE_SIZE < total);
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, _base) = self.get_doc(&Self::manga_url(&manga)).await?;
        let details = parse_manga_details(&doc, &manga.url)?;
        let chapters = parse_chapters(&doc)?;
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
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let image_selector = parse_selector("#chapterImages img")?;
        Ok(doc
            .select(&image_selector)
            .enumerate()
            .map(|(index, image)| {
                let data_src = abs_url(&base, image, "data-src");
                let src = if data_src.is_empty() {
                    abs_url(&base, image, "src")
                } else {
                    data_src
                };
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(src),
                    music_key: None,
                }
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_parse_at_local_midnight() {
        let first = parse_date(Some("Dec 03, 2026"));
        let second = parse_date(Some("Dec 04, 2026"));
        assert_ne!(first, 0);
        assert_eq!(second - first, 86_400_000);
        assert_eq!(parse_date(Some("nonsense")), 0);
    }

    #[test]
    fn statuses_follow_the_site_labels() {
        assert_eq!(parse_status(Some("Ongoing")), 1);
        assert_eq!(parse_status(Some("Completed")), 2);
        assert_eq!(parse_status(Some("Hiatus")), 6);
        assert_eq!(parse_status(Some("On Hold")), 6);
        assert_eq!(parse_status(Some("Canceled")), 5);
        assert_eq!(parse_status(None), 0);
    }

    #[test]
    fn search_urls_follow_the_site_parameters() {
        assert_eq!(
            KuraManga::search_url(1, "love", &[]).ok().as_deref(),
            Some("https://kuramanga.com/search?ajax=1&page=1&name=love")
        );
        let status = FilterChange {
            position: 0,
            select_state: Some(4),
            ..FilterChange::default()
        };
        assert_eq!(
            KuraManga::search_url(2, "", &[status]).ok().as_deref(),
            Some("https://kuramanga.com/search?ajax=1&page=2&status=on_hold")
        );
    }
}
