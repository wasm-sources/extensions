#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod dto;
mod image;
mod proto;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::Selector;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::date::WEEKDAYS;
use crate::dto::Title;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.corocoro.jp";
const API_URL: &str = "https://www.corocoro.jp/api/csr";
const SOURCE_ID: i64 = 7_153_368_437_486_297_689;
const HIDE_LOCKED_PREF_KEY: &str = "hide_locked";

pub struct Corocoroonline {
    info: SourceInfo,
    net: Net,
    now: Clock,
    hide_locked: Mutex<bool>,
}

impl Corocoroonline {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Corocoro Online".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Corocoro Online ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            hide_locked: Mutex::new(false),
        }
    }

    fn hides_locked(&self) -> bool {
        self.hide_locked.lock().is_ok_and(|guard| *guard)
    }

    fn preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF_KEY.to_owned()),
            title: Some("Hide Paid Chapters".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(self.hides_locked()),
            default: false,
        }]
    }

    async fn fetch(&self, url: String) -> Result<Vec<u8>, SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        Ok(response.body)
    }

    async fn ranking(&self, category: Option<&str>) -> Result<MangasPage, SourceError> {
        let body = self.fetch(csr_url(&[("rq", "title/list/ranking")])).await?;
        let rankings = dto::rankings(&proto::parse(&body));
        let ranking = match category {
            None => rankings.first(),
            Some(category) => {
                let (id, kind) = category.split_once(':').unwrap_or_default();
                rankings
                    .iter()
                    .find(|ranking| ranking.tag_id == id && ranking.tag_type == kind)
            }
        };
        let mangas = ranking.map_or_else(Vec::new, |ranking| {
            ranking.manga_list().iter().map(to_manga).collect()
        });
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn update_day(&self, day: &str) -> Result<MangasPage, SourceError> {
        let body = self
            .fetch(csr_url(&[("rq", "title/list/update_day"), ("day", day)]))
            .await?;
        let mangas = dto::latest_titles(&proto::parse(&body))
            .iter()
            .map(to_manga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn series_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let response = self
            .net
            .send(Request::get(url.to_owned()))
            .await?
            .success()?;
        let doc = scraper::Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let link_sel = parse_selector("div.grid > a[href^='/title/']")?;
        let text_sel = parse_selector("p.text-black, p")?;
        let image_sel = parse_selector("img")?;
        let mut mangas = Vec::new();
        for link in doc.select(&link_sel) {
            let id = abs_url(&base, link, "href")
                .and_then(|url| Url::parse(&url).ok())
                .and_then(|url| url.path_segments()?.next_back().map(str::to_owned))
                .unwrap_or_default();
            let title = link
                .select(&text_sel)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing entry title".to_owned()))?;
            mangas.push(SManga {
                url: id,
                title: Some(title),
                thumbnail_url: link
                    .select(&image_sel)
                    .next()
                    .and_then(|img| abs_url(&base, img, "src")),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn detail(&self, manga: &SManga) -> Result<MangaUpdate, SourceError> {
        let body = self
            .fetch(csr_url(&[("rq", "title/detail"), ("title_id", &manga.url)]))
            .await?;
        let details = dto::details(&proto::parse(&body));
        let hide_locked = self.hides_locked();
        let mut chapters: Vec<SChapter> = details
            .chapters
            .iter()
            .filter(|chapter| {
                !hide_locked
                    || chapter
                        .points
                        .as_ref()
                        .is_none_or(|points| points.point.is_none())
            })
            .map(chapter_from)
            .collect();
        let ascending = match (chapters.first(), chapters.last()) {
            (Some(first), Some(last)) => {
                if first.date_upload != last.date_upload {
                    first.date_upload < last.date_upload
                } else if first.chapter_number > -1.0 && last.chapter_number > -1.0 {
                    first.chapter_number < last.chapter_number
                } else {
                    first.url.parse::<i64>().unwrap_or_default()
                        < last.url.parse::<i64>().unwrap_or_default()
                }
            }
            _ => false,
        };
        if ascending {
            chapters.reverse();
        }
        let mut updated = details
            .title
            .map_or_else(SManga::default, |title| to_manga(&title));
        updated.author = details.authors.map(|authors| authors.join(", "));
        updated.description = details.description;
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters,
            related: None,
        })
    }
}

fn to_manga(title: &Title) -> SManga {
    SManga {
        url: title.id.to_string(),
        title: Some(title.name.clone()),
        thumbnail_url: title.thumbnail.clone(),
        ..SManga::default()
    }
}

fn chapter_from(chapter: &dto::Chapter) -> SChapter {
    let locked = chapter
        .points
        .as_ref()
        .is_some_and(|points| points.point.is_some());
    let prefix = if locked { "\u{1f512} " } else { "" };
    let name = format!("{prefix}{}", chapter.name);
    SChapter {
        url: chapter.id.to_string(),
        chapter_number: parse_number(&name).unwrap_or(-1.0),
        name,
        date_upload: chapter.start_epoch.saturating_mul(1000),
        ..SChapter::default()
    }
}

fn parse_number(name: &str) -> Option<f32> {
    let regex = Regex::new(r"第([0-9]+)(?:\.([0-9]+))?話").ok()?;
    let captures = regex.captures(name)?;
    let number = captures.get(1)?.as_str();
    match captures.get(2) {
        Some(decimal) => format!("{number}.{}", decimal.as_str()).parse().ok(),
        None => number.parse().ok(),
    }
}

fn csr_url(params: &[(&str, &str)]) -> String {
    let query: Vec<String> = params
        .iter()
        .map(|(key, value)| format!("{key}={}", encode_query(value)))
        .collect();
    format!("{API_URL}?{}", query.join("&"))
}

fn encode_query(value: &str) -> String {
    use std::fmt::Write;

    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: scraper::ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    collapse_ascii_whitespace(&raw)
}

fn collapse_ascii_whitespace(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pending = false;
    for character in raw.chars() {
        if character.is_ascii_whitespace() {
            pending = true;
            continue;
        }
        if pending && !out.is_empty() {
            out.push(' ');
        }
        pending = false;
        out.push(character);
    }
    out
}

fn abs_url(base: &Url, element: scraper::ElementRef<'_>, attr: &str) -> Option<String> {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).ok().map(Into::into),
        _ => None,
    }
}

#[async_trait]
impl Source for Corocoroonline {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Category".to_owned(),
            values: date::CATEGORIES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        }])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Self::preferences(self))
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(value) = value
            && let Ok(mut guard) = self.hide_locked.lock()
        {
            *guard = value;
        }
        Ok(Self::preferences(self))
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.ranking(None).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.update_day(date::jst_weekday((self.now)())).await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            return self
                .series_list(&format!(
                    "{BASE_URL}/search?keyword={}",
                    encode_query(query)
                ))
                .await;
        }
        let state = filters
            .iter()
            .rev()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .unwrap_or(0);
        let category = date::CATEGORIES
            .get(state)
            .map_or(date::CATEGORIES[0].1, |(_, value)| *value);
        if WEEKDAYS.contains(&category) {
            return self.update_day(category).await;
        }
        if category == "completed" || category == "one-shot" {
            return self
                .series_list(&format!("{BASE_URL}/rensai/{category}"))
                .await;
        }
        self.ranking(Some(category)).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.detail(&manga).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/title/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/chapter/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = csr_url(&[("rq", "chapter/viewer"), ("chapter_id", &chapter.url)]);
        let mut request = Request::post(url, Vec::new());
        "PUT".clone_into(&mut request.method);
        request = request.header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?.success()?;
        let viewer = dto::viewer(&proto::parse(&response.body));
        Ok(viewer
            .pages
            .iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{url}#{}:{}", viewer.key, viewer.iv)),
                music_key: None,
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
        let fragment = Url::parse(&url)
            .ok()
            .and_then(|url| url.fragment().map(str::to_owned));
        let response = self.net.send(Request::get(url)).await?.success()?;
        let fetched = match fragment
            .as_deref()
            .and_then(|fragment| fragment.split_once(':'))
        {
            Some((key, iv)) => Fetched {
                content_type: response
                    .header("content-type")
                    .unwrap_or("image/jpeg")
                    .to_owned(),
                body: image::decrypt(key, iv, &response.body)?,
            },
            None => response.into_fetched(),
        };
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
    fn chapter_numbers_come_from_the_japanese_name() {
        assert_eq!(parse_number("第8話"), Some(8.0));
        assert_eq!(parse_number("🔒 第1.5話"), Some(1.5));
        assert_eq!(parse_number("最終話"), None);
    }

    #[test]
    fn csr_urls_percent_encode_the_request_name() {
        assert_eq!(
            csr_url(&[("rq", "chapter/viewer"), ("chapter_id", "53048")]),
            "https://www.corocoro.jp/api/csr?rq=chapter%2Fviewer&chapter_id=53048"
        );
    }
}
