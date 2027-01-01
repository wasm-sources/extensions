#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::NaiveDate;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde::de::{MapAccess, Visitor};
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.toptoon.net";
const IMAGE_HOST: &str = "https://tw-contents-image.toptoon.net";
const SOURCE_ID: i64 = 1_680_248_666_203_661_128;
const ADULT_COOKIE: &str = "adultStatus=1";

#[derive(Deserialize)]
struct PopularResponse {
    adult: Vec<ComicDto>,
}

#[derive(Deserialize)]
struct ComicDto {
    meta: MetaDto,
    thumbnail: ThumbnailDto,
    id: String,
    #[serde(rename = "lastUpdated")]
    last_updated: Value,
}

#[derive(Deserialize)]
struct MetaDto {
    title: String,
    author: AuthorDto,
}

#[derive(Deserialize)]
struct AuthorDto {
    #[serde(rename = "authorString")]
    author_string: String,
}

#[derive(Deserialize)]
struct ThumbnailDto {
    standard: Value,
}

impl ComicDto {
    fn pub_date(&self) -> String {
        self.last_updated
            .as_object()
            .and_then(|object| object.get("pubDate"))
            .and_then(Value::as_str)
            .unwrap_or("0")
            .to_owned()
    }

    fn thumbnail_url(&self) -> Option<String> {
        let value = match &self.thumbnail.standard {
            Value::Array(values) => values.first()?,
            value @ (Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Object(_)) => value,
        };
        let path = value.as_str()?;
        Url::parse(IMAGE_HOST).ok()?.join(path).ok().map(Into::into)
    }

    fn to_smanga(&self) -> SManga {
        SManga {
            url: format!("/comic/epList/{}", self.id),
            title: Some(self.meta.title.clone()),
            author: Some(self.meta.author.author_string.clone()),
            thumbnail_url: self.thumbnail_url(),
            ..SManga::default()
        }
    }
}

struct Catalog(Vec<ComicDto>);

impl<'de> Deserialize<'de> for Catalog {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct CatalogVisitor;

        impl<'de> Visitor<'de> for CatalogVisitor {
            type Value = Catalog;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a catalog object")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Catalog, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut comics = Vec::new();
                while let Some((_key, value)) = map.next_entry::<String, ComicDto>()? {
                    comics.push(value);
                }
                Ok(Catalog(comics))
            }
        }

        deserializer.deserialize_map(CatalogVisitor)
    }
}

pub struct Toptoon {
    info: SourceInfo,
    net: Net,
}

impl Toptoon {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "TOPTOON頂通".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("TOPTOON頂通 ({})", lang.to_uppercase()),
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

    fn site_request(url: &str) -> Request {
        Request::get(url).header("Cookie", ADULT_COOKIE)
    }

    async fn send(&self, request: Request) -> Result<Response, SourceError> {
        self.net.send(request).await?.success()
    }

    async fn ranking_url(&self) -> Result<String, SourceError> {
        let response = self
            .send(Self::site_request(&format!("{BASE_URL}/ranking")))
            .await?;
        let body = response.text();
        let json_url = body
            .split_once("jsonFileUrl: [\"")
            .and_then(|(_, rest)| rest.split('"').next())
            .ok_or_else(|| SourceError::Other("missing ranking json url".to_owned()))?;
        Ok(format!("https:{}", json_url.replace("\\/", "/")))
    }

    async fn catalog_url(&self) -> Result<String, SourceError> {
        let response = self
            .send(Self::site_request(&format!("{BASE_URL}/search")))
            .await?;
        let body = response.text();
        let json_url = body
            .split_once("var jsonFileUrl = '")
            .and_then(|(_, rest)| rest.split('\'').next())
            .ok_or_else(|| SourceError::Other("missing catalog json url".to_owned()))?;
        Ok(format!("https:{}", json_url.replace("\\/", "/")))
    }

    async fn popular_comics(&self) -> Result<Vec<ComicDto>, SourceError> {
        let url = self.ranking_url().await?;
        let response = self.send(Request::get(url)).await?;
        let popular: PopularResponse = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("ranking json: {error}")))?;
        Ok(popular.adult)
    }

    async fn all_comics(&self) -> Result<Vec<ComicDto>, SourceError> {
        let url = self.catalog_url().await?;
        let response = self.send(Request::get(url)).await?;
        let catalog: Catalog = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("catalog json: {error}")))?;
        Ok(catalog.0)
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.send(Self::site_request(url)).await?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split(|c: char| c.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn doc_base_url(document: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(base_sel) = Selector::parse("base[href]")
        && let Some(base) = document.select(&base_sel).next()
        && let Some(href) = base.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn resolve_url(base: &Url, value: &str) -> String {
    if value.starts_with("//") {
        return format!("{}:{value}", base.scheme());
    }
    base.join(value).map_or_default(Into::into)
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => resolve_url(base, value),
        _ => String::new(),
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

fn escape_markdown(text: &str) -> String {
    let indented = text
        .lines()
        .map(|line| line.trim_start_matches([' ', '\t']))
        .collect::<Vec<_>>()
        .join("\n");
    let mut escaped = String::new();
    for ch in indented.chars() {
        if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

fn to_markdown(element: ElementRef<'_>) -> String {
    escape_markdown(jsoup_text(element).trim())
}

fn format_date(text: Option<&str>) -> i64 {
    text.map(str::trim)
        .filter(|text| !text.is_empty())
        .and_then(|text| NaiveDate::parse_from_str(text, "%Y-%m-%d").ok())
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map_or(0, |midnight| {
            midnight.and_utc().timestamp_millis() - 8 * 3_600_000
        })
}

fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

fn apply_details(manga: &mut SManga, document: &Html, base: &Url) -> Result<(), SourceError> {
    manga.title = Some(
        document
            .select(&selector("section.infoContent div.title")?)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing comic title".to_owned()))?,
    );
    manga.thumbnail_url = document
        .select(&selector("div.comicThumb img")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    manga.author = document
        .select(&selector("section.infoContent div.etc")?)
        .next()
        .map(jsoup_text)
        .and_then(|text| {
            text.split_once("作家 :")
                .map(|(_, rest)| rest.split('|').next().unwrap_or_default().trim().to_owned())
        })
        .filter(|author| !author.is_empty());
    manga.description = document
        .select(&selector("div.comic_story div.desc")?)
        .next()
        .map(to_markdown);
    let mut seen = HashSet::new();
    let genre = document
        .select(&selector("section.infoContent div.hashTag a")?)
        .map(|link| jsoup_text(link))
        .map(|text| text.strip_prefix('#').unwrap_or(&text).to_owned())
        .filter(|genre| seen.insert(genre.clone()))
        .collect::<Vec<_>>()
        .join(", ");
    manga.genre = (!genre.is_empty()).then_some(genre);
    if document
        .select(&selector("div.etc span.comicDayBox")?)
        .next()
        .is_some()
    {
        manga.status = 1;
    }
    manga.initialized = true;
    Ok(())
}

fn parse_chapters(document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let boxes = selector("section.episode_area ul.list_area li.episodeBox")?;
    let link = selector("a")?;
    let locked = selector("button.coin, button.gift, button.waitFree")?;
    let title = selector("div.title")?;
    let subtitle = selector("div.subTitle")?;
    let date = selector("div.pubDate")?;
    let mut chapters = Vec::new();
    for item in document.select(&boxes) {
        let Some(anchor) = item.select(&link).next() else {
            continue;
        };
        let mut name = String::new();
        if item.select(&locked).next().is_some() {
            name.push('🔒');
        }
        let title_text = item
            .select(&title)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing episode title".to_owned()))?;
        name.push_str(&title_text);
        name.push(' ');
        if let Some(subtitle) = item.select(&subtitle).next() {
            name.push_str(&jsoup_text(subtitle));
        }
        let published = item.select(&date).next().map(jsoup_text);
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, anchor, "href")),
            name,
            date_upload: format_date(published.as_deref()),
            ..SChapter::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

#[async_trait]
impl Source for Toptoon {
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
        Ok(MangasPage {
            mangas: self
                .popular_comics()
                .await?
                .iter()
                .map(ComicDto::to_smanga)
                .collect(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let mut comics = self.all_comics().await?;
        comics.sort_by_cached_key(|comic| std::cmp::Reverse(comic.pub_date()));
        Ok(MangasPage {
            mangas: comics.iter().map(ComicDto::to_smanga).collect(),
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: self
                .all_comics()
                .await?
                .iter()
                .map(ComicDto::to_smanga)
                .filter(|manga| {
                    manga
                        .title
                        .as_deref()
                        .is_some_and(|title| contains_ignore_case(title, query))
                        || manga
                            .author
                            .as_deref()
                            .is_some_and(|author| contains_ignore_case(author, query))
                })
                .collect(),
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_document(&Self::manga_url(&manga)).await?;
        apply_details(&mut manga, &document, &base)?;
        let chapters = parse_chapters(&document, &base)?;
        Ok(MangaUpdate {
            manga,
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
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self.get_document(&Self::chapter_url(chapter)).await?;
        Ok(document
            .select(&selector("article.epContent section.imgWrap div.cImg img")?)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "data-src")),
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
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))?;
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
    fn dates_are_the_start_of_the_taipei_day() {
        assert_eq!(format_date(Some("2026-12-04")), 1_796_313_600_000);
        assert_eq!(format_date(Some("bad")), 0);
        assert_eq!(format_date(None), 0);
    }

    #[test]
    fn descriptions_escape_markdown() {
        let document = Html::parse_document("<div class='desc'>A [test] *bold*</div>");
        let element = document
            .select(&Selector::parse("div.desc").expect("selector"))
            .next()
            .expect("desc");
        assert_eq!(to_markdown(element), "A \\[test\\] \\*bold\\*");
    }

    #[test]
    fn catalogs_keep_the_document_order() {
        let catalog: Catalog = serde_json::from_str(
            r#"{"10":{"meta":{"title":"A","author":{"authorString":"a"}},"thumbnail":{"standard":"/a.jpg"},"id":"1","lastUpdated":{}},"2":{"meta":{"title":"B","author":{"authorString":"b"}},"thumbnail":{"standard":"/b.jpg"},"id":"2","lastUpdated":{"pubDate":"2026-01-01 00:00:00"}}}"#,
        )
        .expect("catalog");
        let ids = catalog
            .0
            .iter()
            .map(|comic| comic.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(ids, ["1", "2"]);
        assert_eq!(catalog.0.first().unwrap().pub_date(), "0");
        assert_eq!(catalog.0.get(1).unwrap().pub_date(), "2026-01-01 00:00:00");
    }

    #[test]
    fn thumbnails_resolve_against_the_image_host() {
        let comic: ComicDto = serde_json::from_str(
            r#"{"meta":{"title":"A","author":{"authorString":"a"}},"thumbnail":{"standard":["/a.jpg","/b.jpg"]},"id":"1","lastUpdated":[]}"#,
        )
        .expect("comic");
        assert_eq!(
            comic.thumbnail_url().as_deref(),
            Some("https://tw-contents-image.toptoon.net/a.jpg")
        );
        assert_eq!(comic.to_smanga().url, "/comic/epList/1");
    }
}
