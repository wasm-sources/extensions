mod descramble;
mod filters;
mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::NaiveDate;
use chrono_tz::Europe::Istanbul;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::{Net, Request, Response};
use scraper::{ElementRef, Html};
use serde::Deserialize;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::descramble::{Scramble, descramble};
use crate::html::{
    abs_attr, doc_base_url, full_size, jsoup_text, own_text, parse_selector, path_attr,
    strip_invisible,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://piescans.com";
const SOURCE_ID: i64 = 7_253_944_895_138_761_719;
const LATEST_PER_PAGE: &str = "15";
const LATEST_STYLE: &str = "classic";
const TURKISH_MONTHS: [&str; 12] = [
    "Ocak", "Şubat", "Mart", "Nisan", "Mayıs", "Haziran", "Temmuz", "Ağustos", "Eylül", "Ekim",
    "Kasım", "Aralık",
];

#[derive(Deserialize)]
struct LatestDto {
    data: LatestDataDto,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LatestDataDto {
    html: String,
    #[serde(rename = "max_pages")]
    max_pages: i64,
}

pub struct Piescans {
    info: SourceInfo,
    net: Net,
}

impl Piescans {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Piescans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Piescans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn document(&self, url: Url) -> Result<(Html, Url), SourceError> {
        let response = self.get(url.as_str()).await?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn get(&self, url: &str) -> Result<Response, SourceError> {
        self.net.send(Request::get(url)).await?.success()
    }

    async fn search_page(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = base_url()?;
        if page > 1 {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("base url cannot be a base".to_owned()))?;
            segments.extend(["page", &page.to_string(), ""]);
        }
        let mut pairs = vec![("s", query.to_owned())];
        pairs.extend(
            filters::query_params(filters)
                .into_iter()
                .map(|(key, value)| (key, value.to_owned())),
        );
        url.query_pairs_mut()
            .extend_pairs(pairs.iter().map(|(key, value)| (*key, value.as_str())));
        if let Some(encoded) = url.query().map(|query| query.replace('+', "%20")) {
            url.set_query(Some(&encoded));
        }
        let (doc, base) = self.document(url).await?;
        let selector = parse_selector("div.series-cover-card a.cover-card-link")?;
        let mut mangas = Vec::new();
        for link in doc.select(&selector) {
            let title = link
                .attr("title")
                .ok_or_else(|| SourceError::Other("cover link without title".to_owned()))?;
            mangas.push(SManga {
                title: Some(title.to_owned()),
                thumbnail_url: thumbnail_in(&base, link, "img")?,
                ..manga_with_url(path_attr(&base, link)?)
            });
        }
        let next = parse_selector(".kitmanga-pagenavi .naviright a")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next).next().is_some(),
        })
    }

    async fn fetch_path(&self, path: &str) -> Result<(Html, Url), SourceError> {
        let url = base_url()?
            .join(path)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        self.document(url).await
    }
}

fn base_url() -> Result<Url, SourceError> {
    Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))
}

fn manga_with_url(url: String) -> SManga {
    SManga {
        url,
        title: None,
        thumbnail_url: None,
        author: None,
        artist: None,
        description: None,
        genre: None,
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    }
}

fn latest_body(page: i32) -> Vec<u8> {
    url::form_urlencoded::Serializer::new(String::new())
        .append_pair("action", "kitmanga_load_chapters_page")
        .append_pair("page", &page.to_string())
        .append_pair("per_page", LATEST_PER_PAGE)
        .append_pair("style", LATEST_STYLE)
        .finish()
        .into_bytes()
}

fn parse_latest(data: &LatestDataDto, page: i32) -> Result<MangasPage, SourceError> {
    let base = base_url()?;
    let doc = Html::parse_fragment(&data.html);
    let boxes = parse_selector("div.chapter-box")?;
    let title_link = parse_selector(".title a")?;
    let mut mangas = Vec::new();
    for entry in doc.select(&boxes) {
        let link = entry
            .select(&title_link)
            .next()
            .ok_or_else(|| SourceError::Other("latest entry without title link".to_owned()))?;
        mangas.push(SManga {
            title: Some(jsoup_text(link)),
            thumbnail_url: thumbnail_in(&base, entry, ".poster img")?,
            ..manga_with_url(path_attr(&base, link)?)
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: i64::from(page) < data.max_pages,
    })
}

fn thumbnail_in(
    base: &Url,
    scope: ElementRef<'_>,
    css: &str,
) -> Result<Option<String>, SourceError> {
    let selector = parse_selector(css)?;
    scope
        .select(&selector)
        .next()
        .map(|img| abs_attr(base, img, "src").map(|src| full_size(&src)))
        .transpose()
}

fn parse_details(doc: &Html, base: &Url, path: &str) -> Result<SManga, SourceError> {
    let type_label = parse_selector(".kmk-badge--type")?;
    let kind = doc.select(&type_label).next().map(|el| {
        jsoup_text(el)
            .split('·')
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned()
    });
    let title = parse_selector("h1.kmk-title")?;
    let title_el = doc
        .select(&title)
        .next()
        .ok_or_else(|| SourceError::Other("series page without title".to_owned()))?;
    let pills = parse_selector(".kmk-pills a.kmk-pill")?;
    let mut genres: Vec<String> = Vec::new();
    for label in kind.into_iter().chain(doc.select(&pills).map(jsoup_text)) {
        if !genres.contains(&label) {
            genres.push(label);
        }
    }
    let genre = genres.join(", ");
    Ok(SManga {
        title: Some(own_text(title_el)),
        thumbnail_url: thumbnail_in(base, doc.root_element(), ".kmk-poster img")?,
        genre: (!genre.is_empty()).then_some(genre),
        status: status_code(doc)?,
        description: description(doc, base)?,
        ..manga_with_url(path.to_owned())
    })
}

fn status_code(doc: &Html) -> Result<i32, SourceError> {
    let badge = parse_selector(".kmk-badges .series-status-badge")?;
    let Some(el) = doc.select(&badge).next() else {
        return Ok(0);
    };
    let classes: Vec<&str> = el.value().classes().collect();
    let code = [
        ("status-publishing", 1),
        ("status-finished", 2),
        ("status-on-hiatus", 6),
        ("status-discontinued", 5),
    ]
    .into_iter()
    .find(|(class, _)| classes.contains(class))
    .map_or(0, |(_, code)| code);
    Ok(code)
}

fn description(doc: &Html, base: &Url) -> Result<Option<String>, SourceError> {
    let summary = parse_selector("#kmk-summary-text")?;
    let alt = parse_selector(".kmk-alt")?;
    let mut markdown = MarkdownDescription::default();
    if let Some(el) = doc.select(&summary).next() {
        markdown.description_html(&strip_invisible(&el.html()), base.as_str(), false);
    }
    let alternatives: Vec<String> = doc
        .select(&alt)
        .next()
        .map_or_else(Vec::new, |el| vec![jsoup_text(el)]);
    markdown.alt_titles(&alternatives, "Alternative Names");
    Ok(markdown.build())
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let items = parse_selector("li[data-chapter-id] > a[href]")?;
    let name_sel = parse_selector("[data-chapter-title]")?;
    let date_sel = parse_selector(".chapter-date")?;
    let mut chapters = Vec::new();
    for link in doc.select(&items) {
        let name = link
            .select(&name_sel)
            .next()
            .ok_or_else(|| SourceError::Other("chapter without title".to_owned()))?;
        let date = link
            .select(&date_sel)
            .next()
            .map_or(0, |el| parse_turkish_date(&jsoup_text(el)));
        chapters.push(SChapter {
            url: path_attr(base, link)?,
            name: jsoup_text(name),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: date,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn parse_turkish_date(text: &str) -> i64 {
    let mut parts = text.split_whitespace();
    let (Some(day), Some(month), Some(year)) = (parts.next(), parts.next(), parts.next()) else {
        return 0;
    };
    let Some(month) = TURKISH_MONTHS.iter().position(|name| *name == month) else {
        return 0;
    };
    let (Ok(day), Ok(year), Ok(month)) = (
        day.parse::<u32>(),
        year.parse::<i32>(),
        u32::try_from(month + 1),
    ) else {
        return 0;
    };
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|start| start.and_local_timezone(Istanbul).earliest())
        .map_or(0, |start| start.timestamp_millis())
}

fn scramble_from(img: ElementRef<'_>, tiles: &str) -> Result<Scramble, SourceError> {
    let number = |attr: &str| -> Result<u32, SourceError> {
        img.attr(attr)
            .unwrap_or_default()
            .parse::<u32>()
            .map_err(|error| SourceError::Other(format!("{attr}: {error}")))
    };
    let tiles = tiles
        .split('.')
        .map(|tile| {
            u32::from_str_radix(tile, 36)
                .map_err(|error| SourceError::Other(format!("tile {tile}: {error}")))
        })
        .collect::<Result<Vec<u32>, _>>()?;
    Ok(Scramble {
        cols: number("data-kis-cols")?,
        tile_width: number("data-kis-tw")?,
        tile_height: number("data-kis-th")?,
        tiles,
    })
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        let decoded = (byte == b'%')
            .then(|| bytes.get(index + 1..index + 3))
            .flatten()
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        if let Some(byte) = decoded {
            out.push(byte);
            index += 3;
        } else {
            out.push(byte);
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[async_trait]
impl Source for Piescans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filter_list())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_page(page, "", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/wp-admin/admin-ajax.php");
        let request = Request::post(url, latest_body(page))
            .header("Content-Type", "application/x-www-form-urlencoded");
        let response = self.net.send(request).await?.success()?;
        let parsed: LatestDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        parse_latest(&parsed.data, page)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.search_page(page, query.trim(), filters).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.fetch_path(&manga.url).await?;
        Ok(MangaUpdate {
            manga: parse_details(&doc, &base, &manga.url)?,
            chapters: parse_chapters(&doc, &base)?,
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
        let (doc, base) = self.fetch_path(&chapter.url).await?;
        let items = parse_selector("div.chapter-images div.chapter-item img")?;
        let mut pages = Vec::new();
        for (index, img) in doc.select(&items).enumerate() {
            let url = abs_attr(&base, img, "src")?;
            let image_url = match img.attr("data-kis") {
                None => url,
                Some(tiles) => {
                    let scramble = scramble_from(img, tiles)?;
                    let mut image =
                        Url::parse(&url).map_err(|error| SourceError::Other(error.to_string()))?;
                    let json = serde_json::to_string(&scramble)
                        .map_err(|error| SourceError::Other(error.to_string()))?;
                    image.set_fragment(Some(&json));
                    image.to_string()
                }
            };
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            });
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Err(SourceError::Unsupported),
        }
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let mut image = Url::parse(&url).map_err(|error| SourceError::Other(error.to_string()))?;
        let scramble = image.fragment().map(percent_decode);
        image.set_fragment(None);
        let response = self.get(image.as_str()).await?;
        let fetched = match scramble {
            Some(json) => {
                let scramble: Scramble = serde_json::from_str(&json)
                    .map_err(|error| SourceError::Other(error.to_string()))?;
                Fetched {
                    content_type: "image/jpeg".to_owned(),
                    body: descramble(&response.body, &scramble)?,
                }
            }
            None => response.into_fetched(),
        };
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.get(url).await?.into_fetched())
    }
}
