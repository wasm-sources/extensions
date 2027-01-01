#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{NaiveDate, TimeZone, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::metadata::chapter_number_string;
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://chaostrad.fr";
const SOURCE_ID: i64 = 7_263_540_291_758_019_148;

pub struct ChaosTrad {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl ChaosTrad {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ChaosTrad".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("ChaosTrad ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    async fn series_document(&self) -> Result<(Html, Url), SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/comics")))
            .await?
            .success()?;
        let base = Url::parse(&response.url)
            .or_else(|_| Url::parse(BASE_URL))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((Html::parse_document(&response.text()), base))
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

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css).map_err(|error| SourceError::Other(error.to_string()))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> Option<String> {
    let raw = el.value().attr(attr)?.trim();
    if raw.is_empty() {
        return None;
    }
    base.join(raw).ok().map(Into::into)
}

fn parse_date(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%d/%m/%Y") else {
        return 0;
    };
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Utc.from_utc_datetime(&midnight).timestamp_millis()
}

fn series_from_element(element: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link_sel = parse_selector("a.btn-pill--series")?;
    let img_sel = parse_selector("img.chapter-thumb__image")?;
    let url = element
        .select(&link_sel)
        .next()
        .and_then(|a| a.value().attr("href"))
        .ok_or_else(|| SourceError::Other("missing series link".to_owned()))?
        .to_owned();
    let title = element
        .value()
        .attr("data-title")
        .unwrap_or_default()
        .to_owned();
    let thumbnail_url = element
        .select(&img_sel)
        .next()
        .and_then(|img| abs_url(base, img, "src"));
    Ok(SManga {
        url,
        title: Some(title),
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        ..SManga::default()
    })
}

fn series_details(doc: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
    let hero_title_sel = parse_selector("h1.sl-hero__title")?;
    let nav_title_sel = parse_selector("h1.navbar-title")?;
    let desc_sel = parse_selector(".sl-hero__desc")?;
    let thumb_sel = parse_selector("a.sl-card img")?;
    let title = doc
        .select(&hero_title_sel)
        .next()
        .or_else(|| doc.select(&nav_title_sel).next())
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing series title".to_owned()))?;
    let description = doc
        .select(&desc_sel)
        .next()
        .map(|el| ext_common::markdown::html_to_markdown(&el.inner_html(), base.as_str(), false))
        .filter(|text| !text.trim().is_empty());
    let thumbnail_url = doc
        .select(&thumb_sel)
        .next()
        .and_then(|img| abs_url(base, img, "src"))
        .or_else(|| manga.thumbnail_url.clone());
    Ok(SManga {
        url: manga.url.clone(),
        title: Some(title),
        description,
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..SManga::default()
    })
}

fn chapter_list(doc: &Html, final_url: &Url) -> Result<Vec<SChapter>, SourceError> {
    let card_sel = parse_selector("a.sl-card")?;
    let num_sel = parse_selector(".sl-card__number")?;
    let date_sel = parse_selector(".sl-card__date")?;
    let cards: Vec<ElementRef<'_>> = doc.select(&card_sel).collect();
    if cards.is_empty() {
        let path = final_url.path();
        let number_text = path.rsplit('/').next().unwrap_or_default();
        let num = number_text.parse::<f64>().ok().filter(|n| n.is_finite());
        return Ok(vec![SChapter {
            url: path.to_owned(),
            name: format!("#{number_text}"),
            chapter_number: number_text.parse::<f32>().unwrap_or(-1.0),
            number: num.map(chapter_number_string),
            ..SChapter::default()
        }]);
    }
    let mut out = Vec::with_capacity(cards.len());
    for card in cards {
        let href = card.value().attr("href").unwrap_or_default();
        let number_text = href.rsplit('/').next().unwrap_or_default();
        let name = card
            .select(&num_sel)
            .next()
            .map_or_else(|| format!("#{number_text}"), jsoup_text);
        let date_upload = card
            .select(&date_sel)
            .next()
            .map_or(0, |el| parse_date(&jsoup_text(el)));
        let num = number_text.parse::<f64>().ok().filter(|n| n.is_finite());
        out.push(SChapter {
            url: href.to_owned(),
            name,
            chapter_number: number_text.parse::<f32>().unwrap_or(-1.0),
            number: num.map(chapter_number_string),
            date_upload,
            ..SChapter::default()
        });
    }
    Ok(out)
}

#[async_trait]
impl Source for ChaosTrad {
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
        let (doc, base) = self.series_document().await?;
        let row_sel = parse_selector("div.series-row")?;
        let mut mangas = Vec::new();
        for row in doc.select(&row_sel) {
            mangas.push(series_from_element(row, &base)?);
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.series_document().await?;
        let row_sel = parse_selector("div.series-row")?;
        let mut rows: Vec<(i64, SManga)> = Vec::new();
        for row in doc.select(&row_sel) {
            let ts = row
                .value()
                .attr("data-date")
                .and_then(|v| v.parse::<i64>().ok())
                .unwrap_or(0);
            rows.push((ts, series_from_element(row, &base)?));
        }
        rows.sort_by_key(|a| std::cmp::Reverse(a.0));
        Ok(MangasPage {
            mangas: rows.into_iter().map(|(_, manga)| manga).collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.series_document().await?;
        let row_sel = parse_selector("div.series-row")?;
        let needle = query.trim().to_lowercase();
        let mut mangas = Vec::new();
        for row in doc.select(&row_sel) {
            let manga = series_from_element(row, &base)?;
            if needle.is_empty()
                || manga
                    .title
                    .as_deref()
                    .unwrap_or_default()
                    .to_lowercase()
                    .contains(&needle)
            {
                mangas.push(manga);
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", manga.url)))
            .await?
            .success()?;
        let final_url = Url::parse(&response.url)
            .or_else(|_| Url::parse(BASE_URL))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let doc = Html::parse_document(&response.text());
        let updated_manga = if fetch_details {
            series_details(&doc, &final_url, &manga)?
        } else {
            manga
        };
        let updated_chapters = if fetch_chapters {
            chapter_list(&doc, &final_url)?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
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
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", chapter.url)))
            .await?
            .success()?;
        let base = Url::parse(&response.url)
            .or_else(|_| Url::parse(BASE_URL))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let doc = Html::parse_document(&response.text());
        let sel = parse_selector("div.page-container[data-src]")?;
        Ok(doc
            .select(&sel)
            .enumerate()
            .map(|(index, el)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: abs_url(&base, el, "data-src"),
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
        let url = self.image_url(page).await?;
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
    fn parses_slash_dates() {
        assert_eq!(parse_date("5/1/2026"), 1_767_571_200_000);
        assert_eq!(parse_date("invalid"), 0);
    }
}
