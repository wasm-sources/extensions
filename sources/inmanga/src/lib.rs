#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Local, NaiveDateTime, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;
use url::form_urlencoded;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://inmanga.com";
const IMAGE_CDN: &str = "https://cdn1.intomanga.com";
const SOURCE_ID: i64 = 6_963_106_975_536_326_424;

#[derive(Deserialize)]
struct ResultDto {
    #[serde(default)]
    data: Option<String>,
}

#[derive(Deserialize)]
struct ResultObjectDto<T> {
    success: bool,
    #[serde(default)]
    result: Vec<T>,
}

#[derive(Deserialize, Default)]
struct ChapterDto {
    #[serde(default, rename = "Number")]
    number: Option<f64>,
    #[serde(default, rename = "RegistrationDate")]
    registration_date: String,
    #[serde(default, rename = "Identification")]
    identification: Option<String>,
    #[serde(default, rename = "FriendlyChapterNumber")]
    friendly_chapter_number: Option<String>,
}

impl ChapterDto {
    fn to_schapter(&self) -> SChapter {
        let identification = self.identification.as_deref().unwrap_or("null");
        let friendly = self.friendly_chapter_number.as_deref().unwrap_or("null");
        SChapter {
            url: format!("/chapter/chapterIndexControls?identification={identification}"),
            name: format!("Chapter {friendly}"),
            chapter_number: self.number.map_or(0.0, |number| {
                #[expect(
                    clippy::as_conversions,
                    clippy::cast_possible_truncation,
                    reason = "SChapter.chapter_number is f32"
                )]
                let number = number as f32;
                number
            }),
            date_upload: parse_date(&self.registration_date),
            ..SChapter::default()
        }
    }
}

pub struct InManga {
    info: SourceInfo,
    net: Net,
}

impl InManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "InManga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("InManga ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_request(page: i32, sort_by: i32, query: &str) -> Request {
        let skip = (page - 1) * 10;
        let body = form_urlencoded::Serializer::new(String::new())
            .extend_pairs([
                ("filter[generes][]", "-1".to_owned()),
                ("filter[queryString]", query.to_owned()),
                ("filter[skip]", skip.to_string()),
                ("filter[take]", "10".to_owned()),
                ("filter[sortby]", sort_by.to_string()),
                ("filter[broadcastStatus]", "0".to_owned()),
                ("filter[onlyFavorites]", "false".to_owned()),
                ("d", String::new()),
            ])
            .finish();
        Request::post(
            format!("{BASE_URL}/manga/getMangasConsultResult"),
            body.into_bytes(),
        )
        .header("Content-Type", "application/x-www-form-urlencoded")
    }

    async fn manga_list(
        &self,
        page: i32,
        sort_by: i32,
        query: &str,
    ) -> Result<MangasPage, SourceError> {
        let response = self
            .net
            .send(Self::manga_request(page, sort_by, query))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        parse_manga_list(&doc, &base)
    }

    async fn fetch_manga_details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", manga.url)))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        parse_manga_details(&doc, &base)
    }

    async fn fetch_chapter_list(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let identification = manga.url.rsplit('/').next().unwrap_or_default();
        let response = self
            .net
            .send(
                Request::get(format!(
                    "{BASE_URL}/chapter/getall?mangaIdentification={identification}"
                ))
                .header("X-Requested-With", "XMLHttpRequest"),
            )
            .await?
            .success()?;
        let data: ResultDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse chapters: {error}")))?;
        let Some(data) = data.data.filter(|data| !data.is_empty()) else {
            return Ok(Vec::new());
        };
        let result: ResultObjectDto<ChapterDto> = serde_json::from_str(&data)
            .map_err(|error| SourceError::Other(format!("parse chapters: {error}")))?;
        if !result.success {
            return Ok(Vec::new());
        }
        let mut chapters: Vec<SChapter> =
            result.result.iter().map(ChapterDto::to_schapter).collect();
        chapters.sort_by(|a, b| b.chapter_number.total_cmp(&a.chapter_number));
        Ok(chapters)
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
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(sel) = Selector::parse("base[href]")
        && let Some(base_el) = doc.select(&sel).next()
        && let Some(href) = base_el.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = percent_decode(parsed.path());
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(&percent_decode(query));
            }
            out
        },
    )
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex_value),
                bytes.get(index + 2).copied().and_then(hex_value),
            )
        {
            out.push((high << 4) | low);
            index += 3;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_owned())
}

const fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn parse_date(raw: &str) -> i64 {
    let raw = raw.trim();
    if raw.is_empty() {
        return 0;
    }
    NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S"))
        .ok()
        .and_then(|naive| Local.from_local_datetime(&naive).single())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let link_sel = parse_selector("body > a")?;
    let title_sel = parse_selector("h4.m0")?;
    let image_sel = parse_selector("img")?;
    let elements: Vec<ElementRef<'_>> = doc.select(&link_sel).collect();
    let has_next_page = elements.len() == 10;
    let mut mangas = Vec::with_capacity(elements.len());
    for element in elements {
        let title = element
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let thumbnail_url = element
            .select(&image_sel)
            .next()
            .map(|image| abs_url(base, image, "data-src"))
            .filter(|url| !url.is_empty());
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, element, "href")),
            title: Some(title),
            thumbnail_url,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn parse_status(status: Option<&str>) -> i32 {
    match status {
        Some(status) if status.contains("En emisión") => 1,
        Some(status) if status.contains("Finalizado") => 2,
        _ => 0,
    }
}

fn parse_manga_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let mut manga = SManga::default();
    let info_sel = parse_selector("div.col-md-3 div.panel.widget")?;
    let image_sel = parse_selector("img")?;
    let row_sel = parse_selector("a.list-group-item")?;
    let span_sel = parse_selector("span")?;
    if let Some(info) = doc.select(&info_sel).next() {
        manga.thumbnail_url = info
            .select(&image_sel)
            .next()
            .map(|image| abs_url(base, image, "src"))
            .filter(|url| !url.is_empty());
        let status = info
            .select(&row_sel)
            .find(|row| jsoup_text(*row).to_lowercase().contains("estado"))
            .and_then(|row| row.select(&span_sel).next())
            .map(jsoup_text);
        manga.status = parse_status(status.as_deref());
    }
    let main_sel = parse_selector("div.col-md-9")?;
    if let Some(info) = doc.select(&main_sel).next() {
        let title_sel = parse_selector("h1")?;
        manga.title = Some(
            info.select(&title_sel)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?,
        );
        let description_sel = parse_selector("div.panel-body")?;
        manga.description = info
            .select(&description_sel)
            .next()
            .map(jsoup_text)
            .filter(|text| !text.is_empty());
    }
    manga.initialized = true;
    Ok(manga)
}

fn page_url(manga_id: &str, chapter_id: &str, image_id: &str) -> String {
    format!("{IMAGE_CDN}/i/m/{manga_id}/c/{chapter_id}/o/{image_id}.jpg")
}

#[async_trait]
impl Source for InManga {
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
        self.manga_list(page, 1, "").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list(page, 3, "").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.manga_list(page, 1, query).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut details = if fetch_details {
            self.fetch_manga_details(&manga).await?
        } else {
            manga.clone()
        };
        let chapters = if fetch_chapters {
            self.fetch_chapter_list(&manga).await?
        } else {
            chapters
        };
        details.initialized = true;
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
            manga.map(|manga| format!("{BASE_URL}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", chapter.url)))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let input_sel = parse_selector("input")?;
        let image_sel = parse_selector("img.ImageContainer")?;
        let input_value = |id: &str| {
            doc.select(&input_sel)
                .find(|input| input.attr("id") == Some(id))
                .and_then(|input| input.attr("value"))
                .map(str::to_owned)
                .ok_or_else(|| SourceError::Other(format!("missing input {id}")))
        };
        let chapter_id = input_value("ChapterIdentification")?;
        let manga_id = input_value("MangaIdentification")?;
        Ok(doc
            .select(&image_sel)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page_url(
                    &manga_id,
                    &chapter_id,
                    image.attr("id").unwrap_or_default(),
                )),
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
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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
    fn registration_dates_are_local_timestamps() {
        assert_eq!(parse_date("2026-11-28T21:22:09.0808756"), 1_795_875_729_080);
        assert_eq!(parse_date("2016-08-01T21:38:10"), 1_470_062_290_000);
        assert_eq!(parse_date(""), 0);
        assert_eq!(parse_date("yesterday"), 0);
    }

    #[test]
    fn chapter_fields_become_a_chapter() {
        let dto = ChapterDto {
            number: Some(1200.0),
            registration_date: String::new(),
            identification: Some("ABC".to_owned()),
            friendly_chapter_number: Some("1,200".to_owned()),
        };
        let chapter = dto.to_schapter();
        assert_eq!(
            chapter.url,
            "/chapter/chapterIndexControls?identification=ABC"
        );
        assert_eq!(chapter.name, "Chapter 1,200");
        assert_eq!(chapter.chapter_number, 1200.0);
    }

    #[test]
    fn page_urls_use_the_identifications() {
        assert_eq!(
            page_url("m", "c", "img"),
            "https://cdn1.intomanga.com/i/m/m/c/c/o/img.jpg"
        );
    }

    #[test]
    fn statuses_are_translated() {
        assert_eq!(parse_status(Some("En emisión")), 1);
        assert_eq!(parse_status(Some("Finalizado")), 2);
        assert_eq!(parse_status(Some("Otro")), 0);
        assert_eq!(parse_status(None), 0);
    }

    #[test]
    fn manga_pages_need_ten_results_to_have_a_next_page() {
        let doc = Html::parse_document("<!DOCTYPE html><body></body>");
        let base = Url::parse(BASE_URL).unwrap();
        let page = parse_manga_list(&doc, &base).unwrap();
        assert_eq!(page.mangas.len(), 0);
        assert!(!page.has_next_page);
    }

    #[test]
    fn series_paths_keep_their_unicode_names() {
        assert_eq!(
            strip_domain(
                "https://inmanga.com/ver/manga/Fairy-Tail-La-misi%C3%B3n-de-los-100-a%C3%B1os/abc"
            ),
            "/ver/manga/Fairy-Tail-La-misión-de-los-100-años/abc"
        );
    }
}
