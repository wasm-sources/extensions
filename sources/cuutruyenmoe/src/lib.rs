#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDateTime, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://cuutruyen.moe";
const SOURCE_ID: i64 = 3_973_269_831_131_863_421;
const NAME: &str = "CuuTruyen (unoriginal)";
const PREF_PASSWORD: &str = "website_password";
const DEFAULT_PASSWORD: &str = "5";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const VIETNAM_OFFSET_SECONDS: i32 = 7 * 3600;

static BACKGROUND_IMAGE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"background-image:\s*url\(['"]?(.*?)['"]?\)"#).ok());

const SORTS: &[(&str, &str)] = &[
    ("Mới cập nhật", "-updated_at"),
    ("Mới nhất", "-created_at"),
    ("Cũ nhất", "created_at"),
    ("Xem nhiều", "-views"),
    ("A-Z", "name"),
    ("Z-A", "-name"),
];

const STATUSES: &[(&str, &str)] = &[
    ("Tất cả", "2,1"),
    ("Đang tiến hành", "2"),
    ("Đã hoàn thành", "1"),
];

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .chars()
        .map(|character| match character {
            '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{feff}' => ' ',
            other => other,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn resolve_url(base: &Url, raw: &str) -> String {
    let value = raw.trim();
    if value.is_empty() {
        return String::new();
    }
    base.join(value).map_or_default(Into::into)
}

fn abs_attr(base: &Url, element: ElementRef<'_>, attribute: &str) -> String {
    element
        .attr(attribute)
        .map_or_else(String::new, |raw| resolve_url(base, raw))
}

fn without_domain(url: &str) -> String {
    url.strip_prefix(BASE_URL)
        .map_or_else(|| url.to_owned(), str::to_owned)
}

fn background_image(element: ElementRef<'_>) -> Option<String> {
    let style = element.attr("style")?;
    BACKGROUND_IMAGE_RE
        .as_ref()?
        .captures(style)
        .and_then(|captures| captures.get(1))
        .map(|url| url.as_str().to_owned())
}

fn image_url(element: ElementRef<'_>, base: &Url) -> Option<String> {
    ["src", "data-src", "data-original", "data-lazy-src"]
        .into_iter()
        .map(|attribute| abs_attr(base, element, attribute))
        .find(|url| !url.is_empty())
}

fn parse_date(value: Option<&str>) -> i64 {
    let Some(value) = value else {
        return 0;
    };
    let Some(date) = NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S").ok() else {
        return 0;
    };
    FixedOffset::east_opt(VIETNAM_OFFSET_SECONDS)
        .and_then(|zone| zone.from_local_datetime(&date).earliest())
        .map_or(0, |value| value.timestamp_millis())
}

fn document_base(response: &Response) -> Result<Url, SourceError> {
    Url::parse(&response.url)
        .map_err(|error| SourceError::Other(format!("invalid url {}: {error}", response.url)))
}

fn parse_manga_page(response: &Response) -> Result<MangasPage, SourceError> {
    let base = document_base(response)?;
    let document = Html::parse_document(&response.text());
    let item = selector("div.manga-vertical")?;
    let link = selector("div.p-2 a")?;
    let cover = selector("div.cover")?;
    let mut mangas = Vec::new();
    for element in document.select(&item) {
        let link_element = element
            .select(&link)
            .next()
            .ok_or_else(|| SourceError::Other("Manga linki bulunamadı".to_owned()))?;
        mangas.push(SManga {
            url: without_domain(&abs_attr(&base, link_element, "href")),
            title: Some(jsoup_text(link_element)),
            thumbnail_url: element.select(&cover).next().and_then(background_image),
            ..SManga::default()
        });
    }
    let current_page = Url::parse(&response.url)
        .ok()
        .and_then(|url| {
            url.query_pairs()
                .find(|(key, _)| key == "page")
                .and_then(|(_, value)| value.parse::<i32>().ok())
        })
        .unwrap_or(1);
    let next_marker = format!("page={}", current_page + 1);
    let next = selector(&format!(r#"a[href*="{next_marker}"]"#))?;
    Ok(MangasPage {
        mangas,
        has_next_page: document.select(&next).next().is_some(),
    })
}

fn parse_details(document: &Html, manga: &SManga) -> Result<SManga, SourceError> {
    let title = document
        .select(&selector("span.grow.text-lg")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("Manga başlığı bulunamadı".to_owned()))?;
    let mut updated = SManga {
        url: manga.url.clone(),
        title: Some(title),
        author: document
            .select(&selector(r#"a[href*="/tac-gia/"]"#)?)
            .next()
            .map(jsoup_text),
        genre: Some(
            document
                .select(&selector(
                    r#"div.mt-2.flex.flex-wrap.gap-1 a[href*="/the-loai/"]"#,
                )?)
                .map(jsoup_text)
                .collect::<Vec<_>>()
                .join(", "),
        ),
        thumbnail_url: document
            .select(&selector("div.cover-frame div.cover, div.cover-frame")?)
            .next()
            .and_then(background_image),
        ..SManga::default()
    };
    let plot_selector = selector("div.mg-plot")?;
    let paragraph_selector = selector("p")?;
    let paragraphs: Vec<String> =
        document
            .select(&plot_selector)
            .next()
            .map_or_else(Vec::new, |plot| {
                plot.select(&paragraph_selector)
                    .skip(1)
                    .map(jsoup_text)
                    .collect()
            });
    let description = paragraphs.join("\n").trim().to_owned();
    updated.description = Some(description).filter(|text| !text.is_empty());
    let status = document
        .select(&selector(
            r#"a[href*="filter[status]"] span, a[href*="filter%5Bstatus%5D"] span"#,
        )?)
        .next()
        .map(jsoup_text);
    updated.status = match status {
        Some(text) if text.contains("Đã hoàn thành") => 2,
        Some(text) if text.contains("Đang tiến hành") => 1,
        _ => 0,
    };
    Ok(updated)
}

fn parse_chapters(document: &Html) -> Result<Vec<SChapter>, SourceError> {
    let base = Url::parse(BASE_URL)
        .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
    let item = selector("ul.overflow-y-auto a[href*=\"/truyen/\"]")?;
    let name = selector("div.grow span.text-ellipsis, div.grow span.truncate")?;
    let time = selector("span.timeago[datetime]")?;
    let mut chapters: Vec<SChapter> = Vec::new();
    for element in document.select(&item) {
        let chapter_name = element.select(&name).next().map_or_default(jsoup_text);
        if chapter_name.is_empty() {
            continue;
        }
        let url = without_domain(&abs_attr(&base, element, "href"));
        if chapters.iter().any(|chapter| chapter.url == url) {
            continue;
        }
        let date = element
            .select(&time)
            .next()
            .and_then(|element| element.attr("datetime"));
        chapters.push(SChapter {
            url,
            name: chapter_name,
            date_upload: parse_date(date),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

pub struct Cuutruyenmoe {
    info: SourceInfo,
    net: Net,
}

impl Cuutruyenmoe {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn get_document(&self, url: &str) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn listing(&self, url: String) -> Result<MangasPage, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        parse_manga_page(&response)
    }

    fn build_preferences() -> Vec<Preference> {
        vec![Preference::EditTextPreference {
            key: Some(PREF_PASSWORD.to_owned()),
            title: Some("Mật khẩu truy cập website".to_owned()),
            summary: Some(format!("Mặc định: {DEFAULT_PASSWORD}")),
            visible: true,
            enabled: true,
            current_value: Some(DEFAULT_PASSWORD.to_owned()),
            default: Some(DEFAULT_PASSWORD.to_owned()),
            dialog_title: None,
            dialog_message: None,
            text: None,
        }]
    }
}

#[async_trait]
impl Source for Cuutruyenmoe {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sắp xếp".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Select {
                name: "Trạng thái".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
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
        Ok(Self::build_preferences())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Self::build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(format!(
            "{BASE_URL}/tim-kiem?sort=-views&filter[status]=2,1&page={page}"
        ))
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.listing(format!(
            "{BASE_URL}/tim-kiem?sort=-updated_at&filter[status]=2,1&page={page}"
        ))
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort_index = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(0);
        let sort = SORTS
            .get(sort_index)
            .map_or(SORTS[0].1, |(_, value)| *value);
        let status_index = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(0);
        let status = STATUSES
            .get(status_index)
            .map_or(STATUSES[0].1, |(_, value)| *value);
        let mut url = Url::parse(&format!("{BASE_URL}/tim-kiem"))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("sort", sort);
            if !status.is_empty() {
                pairs.append_pair("filter[status]", status);
            }
            if !query.is_empty() {
                pairs.append_pair("keyword", query);
            }
            pairs.append_pair("page", &page.to_string());
        }
        let response = self
            .net
            .send(Request::get(url.to_string()))
            .await?
            .success()?;
        parse_manga_page(&response)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let document = self.get_document(&Self::manga_url(&manga)).await?;
        let mut updated = parse_details(&document, &manga)?;
        updated.initialized = true;
        Ok(MangaUpdate {
            manga: updated,
            chapters: parse_chapters(&document)?,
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
        let response = self
            .net
            .send(Request::get(Self::chapter_url(chapter)))
            .await?
            .success()?;
        let base = document_base(&response)?;
        let document = Html::parse_document(&response.text());
        let images: Vec<String> = document
            .select(&selector("div.text-center > img.max-w-full")?)
            .filter_map(|image| image_url(image, &base))
            .collect();
        if images.is_empty() {
            return Err(SourceError::Other("Could not find image data".to_owned()));
        }
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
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
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _ = sender.send(100).await;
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
    fn chapter_dates_use_vietnam_time() {
        assert_eq!(parse_date(Some("2026-03-20 05:06:30")), 1_773_957_990_000);
        assert_eq!(parse_date(Some("2026-03-20T05:06:30")), 0);
        assert_eq!(parse_date(None), 0);
    }

    #[test]
    fn background_images_come_from_the_style_attribute() {
        let document = Html::parse_fragment(
            r#"<div class="cover" style="background-image: url('https://cdn.example/a.jpg')"></div>"#,
        );
        let element = document
            .select(&selector("div.cover").expect("selector"))
            .next();
        assert_eq!(
            element.and_then(background_image),
            Some("https://cdn.example/a.jpg".to_owned())
        );
    }

    #[test]
    fn urls_lose_the_domain() {
        assert_eq!(
            without_domain("https://cuutruyen.moe/truyen/higanjima"),
            "/truyen/higanjima"
        );
        assert_eq!(without_domain("/truyen/higanjima"), "/truyen/higanjima");
    }
}
