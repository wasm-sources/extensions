mod html;
mod settings;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{Element, ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

use crate::html::{abs_url, jsoup_text, jsoup_text_without, parse_selector, strip_domain};
use crate::settings::Settings;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://teletruyen.com";
const SOURCE_ID: i64 = 7_833_855_011_739_264_901;
const VIETNAM_OFFSET_SECONDS: i32 = 7 * 60 * 60;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

static CHAPTER_NAME_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)Chap\s+(\d+(?:\.\d+)?)").ok());

pub struct TeleTruyen {
    info: SourceInfo,
    net: Net,
    settings: Settings,
}

impl TeleTruyen {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "TeleTruyen".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("TeleTruyen ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            settings: Settings::new(BASE_URL),
        }
    }

    fn base_url(&self) -> String {
        self.settings.base_url()
    }

    fn document(url: &str) -> Result<Url, SourceError> {
        Url::parse(url).map_err(|error| SourceError::Other(format!("invalid url: {error}")))
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Self::document(&response.url)?;
        Ok((doc, base))
    }

    async fn list(&self, page: i32, sort_path: &str) -> Result<MangasPage, SourceError> {
        let url = format!("{}/danh-sach/{sort_path}?page={page}", self.base_url());
        let (doc, base) = self.get_doc(url).await?;
        parse_manga_list(&doc, &base, page)
    }

    async fn search_list(&self, page: i32, query: &str) -> Result<MangasPage, SourceError> {
        let base = self.base_url();
        let url = if query.trim().is_empty() {
            format!("{base}/tim-kiem-nang-cao?page={page}")
        } else {
            format!(
                "{base}/tim-kiem-nang-cao?keyword={}&page={page}",
                encode_url(query)
            )
        };
        let (doc, doc_base) = self.get_doc(url).await?;
        parse_manga_list(&doc, &doc_base, page)
    }
}

fn encode_url(value: &str) -> String {
    form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

fn parse_manga_list(doc: &Html, base: &Url, page: i32) -> Result<MangasPage, SourceError> {
    let card_selector = parse_selector(".comic-item")?;
    let link_selector = parse_selector("a[href]:has(h3.comic-title)")?;
    let image_selector = parse_selector("img")?;
    let mangas = doc
        .select(&card_selector)
        .filter_map(|card| card.select(&link_selector).next().map(|link| (card, link)))
        .map(|(card, link)| SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(jsoup_text(link)),
            thumbnail_url: card
                .select(&image_selector)
                .next()
                .map(|image| thumbnail(base, image))
                .filter(|url| !url.is_empty()),
            ..SManga::default()
        })
        .collect();
    let next = format!("a[href*='page={}']", page + 1);
    let next_selector = parse_selector(&next)?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_selector).next().is_some(),
    })
}

fn thumbnail(base: &Url, image: scraper::ElementRef<'_>) -> String {
    let data_src = abs_url(base, image, "data-src");
    if data_src.is_empty() {
        abs_url(base, image, "src")
    } else {
        data_src
    }
}

fn parse_date(text: &str) -> i64 {
    let mut parts = text.trim().split('/');
    let (Some(day), Some(month), Some(year)) = (parts.next(), parts.next(), parts.next()) else {
        return 0;
    };
    let (Ok(day), Ok(month), Ok(year)) = (
        day.trim().parse::<u32>(),
        month.trim().parse::<u32>(),
        year.trim().parse::<i32>(),
    ) else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(VIETNAM_OFFSET_SECONDS) else {
        return 0;
    };
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|datetime| offset.from_local_datetime(&datetime).single())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn status_of(doc: &Html) -> Result<i32, SourceError> {
    let strong_selector = parse_selector(".comic-intro-text strong")?;
    let status = doc.select(&strong_selector).find_map(|strong| {
        let own = jsoup_text(strong);
        if !own.starts_with("Tình trạng:") {
            return None;
        }
        let span = strong.next_sibling_element()?;
        (span.value().name() == "span").then(|| jsoup_text(span))
    });
    Ok(status.map_or(0, |label| {
        if label.contains("Đang tiến hành") {
            1
        } else if label.contains("Đã hoàn thành") {
            2
        } else {
            0
        }
    }))
}

fn parse_details(doc: &Html, manga: &SManga, base: &Url) -> Result<SManga, SourceError> {
    let title_selector = parse_selector("h2.info-title")?;
    let author_selector = parse_selector("a[href*='/tac-gia/']")?;
    let genre_selector = parse_selector(".comic-info a[href*='/the-loai/']")?;
    let info_selector = parse_selector(".comic-info")?;
    let image_selector = parse_selector(".col-sm-4 > img")?;
    let description_selector = parse_selector("div.hide-long-text")?;
    let shadow_selector = parse_selector(".hide-long-text-shadow")?;

    let title = doc
        .select(&title_selector)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("info-title not found".to_owned()))?;
    let mut genre_urls: Vec<String> = Vec::new();
    let mut genres: Vec<String> = Vec::new();
    for link in doc.select(&genre_selector) {
        let href = link.attr("href").unwrap_or_default().to_owned();
        if genre_urls.contains(&href) {
            continue;
        }
        genre_urls.push(href);
        genres.push(jsoup_text(link));
    }
    let thumbnail_url = doc
        .select(&info_selector)
        .next()
        .and_then(|info| info.parent().and_then(ElementRef::wrap))
        .and_then(|parent| parent.select(&image_selector).next())
        .map(|image| thumbnail(base, image));
    let description = doc
        .select(&description_selector)
        .next()
        .map(|element| jsoup_text_without(element, &shadow_selector));
    Ok(SManga {
        url: manga.url.clone(),
        title: Some(title),
        author: doc.select(&author_selector).next().map(jsoup_text),
        description,
        genre: Some(genres.join(", ")),
        status: status_of(doc)?,
        thumbnail_url,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let row_selector = parse_selector("table tr")?;
    let link_selector = parse_selector("a[href*='/chuong-']")?;
    let date_selector = parse_selector("td.hidden-xs.hidden-sm")?;
    let mut chapters = Vec::new();
    for row in doc.select(&row_selector) {
        let Some(link) = row.select(&link_selector).next() else {
            continue;
        };
        let link_text = jsoup_text(link);
        let name = CHAPTER_NAME_RE
            .as_ref()
            .and_then(|regex| regex.find(&link_text))
            .map(|found| found.as_str().to_owned());
        let Some(name) = name else {
            continue;
        };
        let date = row
            .select(&date_selector)
            .next()
            .map(jsoup_text)
            .map_or(0, |text| parse_date(&text));
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name,
            chapter_number: -1.0,
            date_upload: date,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

#[async_trait]
impl Source for TeleTruyen {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: FILTER_HINT.to_owned(),
        }])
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
        self.list(page, "xem-nhieu").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, "truyen-moi-cap-nhat").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.search_list(page, query).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{}{}", self.base_url(), manga.url);
        let (doc, base) = self.get_doc(url).await?;
        Ok(MangaUpdate {
            manga: parse_details(&doc, &manga, &base)?,
            chapters: parse_chapters(&doc, &base)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.base_url();
        let manga_url = manga.map(|manga| format!("{base}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{}{}", self.base_url(), chapter.url);
        let (doc, base) = self.get_doc(url).await?;
        let image_selector = parse_selector("#view-chapter img[data-src]")?;
        Ok(doc
            .select(&image_selector)
            .filter_map(|image| {
                let url = abs_url(&base, image, "data-src");
                (!url.is_empty()).then_some(url)
            })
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
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(url).header("Referer", format!("{}/", self.base_url())))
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

    fn html(source: &str) -> Html {
        Html::parse_document(source)
    }

    fn base() -> Url {
        Url::parse(BASE_URL).unwrap()
    }

    #[test]
    fn dates_are_midnight_in_vietnam() {
        assert_eq!(parse_date("25/09/2026"), 1_790_269_200_000);
        assert_eq!(parse_date("23/09/2026"), 1_790_096_400_000);
        assert_eq!(parse_date(""), 0);
        assert_eq!(parse_date("2026-09-25"), 0);
    }

    #[test]
    fn chapter_names_keep_only_the_number() {
        let doc = html(
            "<table><tr><td><a href=\"https://teletruyen.com/x/chuong-3\"><span>Truyện – Chap 3</span><span>Chương 3</span></a></td><td class=\"hidden-xs hidden-sm\">23/09/2026</td></tr></table>",
        );
        let chapters = parse_chapters(&doc, &base()).unwrap();
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters.first().unwrap().name, "Chap 3");
        assert_eq!(chapters.first().unwrap().url, "/x/chuong-3");
        assert_eq!(chapters.first().unwrap().date_upload, 1_790_096_400_000);
    }

    #[test]
    fn the_list_url_is_encoded_like_java() {
        assert_eq!(encode_url("truyện mới"), "truy%E1%BB%87n+m%E1%BB%9Bi");
    }

    #[test]
    fn the_status_label_maps_to_a_status() {
        let doc = html(
            "<p class=\"comic-intro-text\"><strong>Tình trạng:</strong><span class=\"comic-stt\">Đã hoàn thành</span></p>",
        );
        assert_eq!(status_of(&doc).unwrap(), 2);
        let doc = html("<p class=\"comic-intro-text\"><strong>Tình trạng:</strong></p>");
        assert_eq!(status_of(&doc).unwrap(), 0);
    }
}
