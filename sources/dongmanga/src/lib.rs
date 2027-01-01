mod dto;
mod html;
mod markdown;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::cmp::Reverse;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

use crate::dto::{PagesDto, Series};
use crate::html::{abs_url, jsoup_text, parse_selector};
use crate::markdown::{alt_title_list, to_markdown};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://dongmanga.com";
const SOURCE_ID: i64 = 412_880_068_769_253_150;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const UNKNOWN_STATUS: i32 = 0;
const ONGOING_STATUS: i32 = 1;
const COMPLETED_STATUS: i32 = 2;
const ALT_TITLE_SEPARATOR: char = '\u{fe31}';

pub struct DongManga {
    info: SourceInfo,
    net: Net,
}

impl DongManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ดองมังงะ".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("ดองมังงะ ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: String) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn fetch_series(&self) -> Result<Vec<Series>, SourceError> {
        let doc = self
            .get_doc(format!("{BASE_URL}/forum.php?mod=guide"))
            .await?;
        let selector = parse_selector("script#dz8idx")?;
        let Some(script) = doc.select(&selector).next() else {
            return Err(SourceError::Other("missing script#dz8idx".to_owned()));
        };
        serde_json::from_str(&script.text().collect::<String>())
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }
}

fn page_of(series: &[Series]) -> MangasPage {
    MangasPage {
        mangas: series.iter().map(Series::to_manga).collect(),
        has_next_page: false,
    }
}

fn categories(series: &[Series]) -> Vec<String> {
    let mut categories: Vec<String> = Vec::new();
    for category in series.iter().filter_map(|series| series.category.clone()) {
        if !categories.iter().any(|known| known == &category) {
            categories.push(category);
        }
    }
    categories
}

fn state_value(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

fn selected_category(filters: &[FilterChange], series: &[Series]) -> Option<String> {
    let state = state_value(filters, 0);
    if state == 0 {
        return None;
    }
    categories(series).get(state - 1).cloned()
}

fn details(doc: &Html, base: &Url, fid: &str) -> Result<SManga, SourceError> {
    let header_selector = parse_selector("section.dz8-sh")?;
    let Some(header) = doc.select(&header_selector).next() else {
        return Err(SourceError::Other("missing section.dz8-sh".to_owned()));
    };
    let title_selector = parse_selector("h1")?;
    let Some(title) = header.select(&title_selector).next().map(jsoup_text) else {
        return Err(SourceError::Other("missing h1".to_owned()));
    };
    let cover_selector = parse_selector(".dz8-sh-cov img")?;
    let genre_selector = parse_selector(".dz8-shchip-genre")?;
    let stamp_selector = parse_selector(".dz8-sh-tags .dz8-stamp")?;
    let alt_selector = parse_selector(".dz8-sh-alt")?;
    let desc_selector = parse_selector("#dz8desc")?;
    let alt_titles: Vec<String> = header
        .select(&alt_selector)
        .next()
        .map(jsoup_text)
        .map(|text| match text.split_once(": ") {
            Some((_, rest)) => rest.to_owned(),
            None => text,
        })
        .map_or_else(Vec::new, |text| {
            text.split(ALT_TITLE_SEPARATOR)
                .map(str::trim)
                .filter(|alt| !alt.is_empty() && *alt != title)
                .map(str::to_owned)
                .collect()
        });
    let mut sections = Vec::new();
    if let Some(desc) = header.select(&desc_selector).next() {
        let rendered = to_markdown(desc, Some(base), false);
        if !rendered.is_empty() {
            sections.push(rendered);
        }
    }
    if let Some(list) = alt_title_list(&alt_titles) {
        sections.push(list);
    }
    Ok(SManga {
        url: fid.to_owned(),
        title: Some(title),
        thumbnail_url: header
            .select(&cover_selector)
            .next()
            .map(|image| abs_url(base, image, "src")),
        artist: None,
        author: None,
        alt_titles,
        description: if sections.is_empty() {
            None
        } else {
            Some(sections.join("\n\n"))
        },
        genre: header
            .select(&genre_selector)
            .next()
            .map(jsoup_text)
            .map(|text| match text.split_once(' ') {
                Some((_, rest)) => rest.to_owned(),
                None => text,
            }),
        status: match header
            .select(&stamp_selector)
            .next()
            .map(jsoup_text)
            .as_deref()
        {
            Some("กำลังออก") => ONGOING_STATUS,
            Some("จบแล้ว") => COMPLETED_STATUS,
            _ => UNKNOWN_STATUS,
        },
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

fn chapter_list(doc: &Html) -> Result<Vec<SChapter>, SourceError> {
    let translator_selector = parse_selector(".dz8-sh-chips a[href*=uid] b")?;
    let translator = doc.select(&translator_selector).next().map(jsoup_text);
    let index_selector = parse_selector("script#dz8chidx")?;
    let Some(script) = doc.select(&index_selector).next() else {
        return Err(SourceError::Other("missing script#dz8chidx".to_owned()));
    };
    let entries: Vec<Vec<serde_json::Value>> =
        serde_json::from_str(&script.text().collect::<String>())
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
    Ok(entries
        .into_iter()
        .filter(|entry| dto::int(entry.get(3)) == 0)
        .map(|entry| SChapter {
            url: dto::long(entry.get(1)).to_string(),
            name: dto::string(entry.get(2)),
            number: dto::string(entry.first())
                .parse::<f64>()
                .ok()
                .map(ext_common::metadata::chapter_number_string),
            scanlators: translator.iter().cloned().collect(),
            chapter_number: dto::string(entry.first()).parse::<f32>().unwrap_or(-1.0),
            scanlator: translator.clone(),
            date_upload: dto::long(entry.get(5)) * 1000,
            memo: Map::new(),
            ..Default::default()
        })
        .collect())
}

#[async_trait]
impl Source for DongManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "สถานะเรื่อง".to_owned(),
                values: vec![
                    "ทั้งหมด".to_owned(),
                    "กำลังอัปเดต".to_owned(),
                    "จบแล้ว".to_owned(),
                ],
                default: 0,
            },
            Filter::Select {
                name: "เรียงลำดับ".to_owned(),
                values: vec![
                    "ยอดอ่าน".to_owned(),
                    "อัปเดตล่าสุด".to_owned(),
                    "คะแนน".to_owned(),
                    "ชื่อ ก-ฮ".to_owned(),
                ],
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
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
        let mut series = self.fetch_series().await?;
        series.sort_by_key(|series| Reverse(series.views));
        Ok(page_of(&series))
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mut series = self.fetch_series().await?;
        series.sort_by_key(|series| Reverse(series.last_thread_id));
        Ok(page_of(&series))
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let series = self.fetch_series().await?;
        let category = selected_category(filters, &series);
        let status = state_value(filters, 1);
        let sort = state_value(filters, 2);
        let terms: Vec<String> = query
            .to_lowercase()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let mut filtered: Vec<Series> = series
            .into_iter()
            .filter(|entry| {
                category
                    .as_ref()
                    .is_none_or(|category| entry.category.as_ref() == Some(category))
            })
            .filter(|entry| status == 0 || entry.is_ended() == (status == 2))
            .filter(|entry| terms.iter().all(|term| entry.search_text().contains(term)))
            .collect();
        match sort {
            1 => filtered.sort_by_key(|entry| Reverse(entry.last_thread_id)),
            2 => filtered.sort_by(|left, right| {
                right
                    .rating
                    .total_cmp(&left.rating)
                    .then_with(|| right.votes.cmp(&left.votes))
                    .then_with(|| right.views.cmp(&left.views))
            }),
            3 => filtered.sort_by(|left, right| left.name.cmp(&right.name)),
            _ => filtered.sort_by_key(|entry| Reverse(entry.views)),
        }
        Ok(page_of(&filtered))
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let doc = self
            .get_doc(format!("{BASE_URL}/forum-{}-1.html", manga.url))
            .await?;
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        let mut details = details(&doc, &base, &manga.url)?;
        details.initialized = true;
        let chapters = chapter_list(&doc)?;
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
            manga.map(|manga| format!("{BASE_URL}/forum-{}-1.html", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}/thread-{}-1-1.html", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = format!("{BASE_URL}/thread-{}-1-1.html", chapter.url);
        let token = {
            let doc = self.get_doc(chapter_url.clone()).await?;
            let token_selector = parse_selector("#dz8pages[data-pg]")?;
            doc.select(&token_selector)
                .next()
                .and_then(|pages| pages.attr("data-pg").map(str::to_owned))
        };
        let Some(token) = token else {
            return Ok(Vec::new());
        };
        let body = form_urlencoded::Serializer::new(String::new())
            .append_pair("pg", &token)
            .finish();
        let response = self
            .net
            .send(
                Request::post(
                    format!("{BASE_URL}/plugin.php?id=dong_wallet:pages"),
                    body.into_bytes(),
                )
                .header("X-Requested-With", "XMLHttpRequest")
                .header("Content-Type", "application/x-www-form-urlencoded")
                .header("Referer", chapter_url),
            )
            .await?
            .success()?;
        let pages: PagesDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        Ok(pages
            .img
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect())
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
        let fetched = self.fetch_thumbnail(&self.image_url(page).await?).await?;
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
