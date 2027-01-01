#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use percent_encoding::percent_decode_str;
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://holoearth.com";
const NAME: &str = "HOLONOMETRIA";
const HOST_OFFSET_SECONDS: i32 = 7 * 3600;

const BLOCK_TAGS: &[&str] = &[
    "html",
    "head",
    "body",
    "frameset",
    "script",
    "noscript",
    "style",
    "meta",
    "link",
    "title",
    "frame",
    "noframes",
    "section",
    "nav",
    "aside",
    "hgroup",
    "header",
    "footer",
    "p",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "ul",
    "ol",
    "pre",
    "div",
    "blockquote",
    "hr",
    "address",
    "figure",
    "figcaption",
    "form",
    "fieldset",
    "ins",
    "del",
    "dl",
    "dt",
    "dd",
    "li",
    "table",
    "caption",
    "thead",
    "tfoot",
    "tbody",
    "colgroup",
    "col",
    "tr",
    "th",
    "td",
    "video",
    "audio",
    "canvas",
    "details",
    "menu",
    "plaintext",
    "template",
    "article",
    "main",
    "center",
    "dir",
];

pub struct Holonometria {
    info: SourceInfo,
    lang_path: String,
    net: Net,
}

impl Holonometria {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = match lang {
            "ja" => 8_779_183_423_368_672_304,
            "id" => 5_054_301_488_874_110_968,
            _ => 1_334_492_919_632_049_277,
        };
        let lang_path = if lang == "ja" {
            String::new()
        } else {
            format!("{lang}/")
        };
        Self {
            info: SourceInfo {
                id,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            lang_path,
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = doc_base_url(&document, &response.url)?;
        Ok((document, base))
    }

    async fn popular_page(&self) -> Result<MangasPage, SourceError> {
        let (document, base) = self
            .get_doc(&format!(
                "{BASE_URL}/{}alt/holonometria/manga/",
                self.lang_path
            ))
            .await?;
        parse_manga_list(&document, &base)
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

fn npe() -> SourceError {
    SourceError::Other("java.lang.NullPointerException: null".to_owned())
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    append_text(element, &mut raw);
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn append_text(element: ElementRef<'_>, out: &mut String) {
    for child in element.children() {
        match child.value() {
            Node::Text(text) => out.push_str(&text.text),
            Node::Element(_) => {
                if let Some(child) = ElementRef::wrap(child) {
                    let name = child.value().name();
                    if !out.is_empty()
                        && (name == "br" || BLOCK_TAGS.contains(&name))
                        && !out.ends_with(char::is_whitespace)
                    {
                        out.push(' ');
                    }
                    append_text(child, out);
                }
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

fn elements_text<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> String {
    elements
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn doc_base_url(document: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(sel) = Selector::parse("base[href]")
        && let Some(base_element) = document.select(&sel).next()
        && let Some(href) = base_element.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn percent_decode(value: &str) -> String {
    percent_decode_str(value).decode_utf8_lossy().into_owned()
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
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(&percent_decode(fragment));
            }
            out
        },
    )
}

fn parse_manga_list(document: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let item_selector = selector(".manga__item")?;
    let link_selector = selector("a")?;
    let title_selector = selector(".manga__title")?;
    let image_selector = selector("img")?;
    let mut mangas = Vec::new();
    for item in document.select(&item_selector) {
        let link = item.select(&link_selector).next().ok_or_else(npe)?;
        let title = elements_text(item.select(&title_selector));
        let thumbnail_url = item
            .select(&image_selector)
            .next()
            .map(|image| abs_url(base, image, "src"));
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(title),
            thumbnail_url,
            ..SManga::default()
        });
    }
    Ok(MangasPage {
        mangas,
        has_next_page: false,
    })
}

fn person_field(document: &Html, keywords: &[&str]) -> Option<String> {
    let person = document
        .select(&selector(".manga-detail__person").ok()?)
        .next()?;
    let html = person.inner_html();
    let value = html.split("<br>").find(|line| {
        let lower = line.to_lowercase();
        keywords.iter().any(|keyword| lower.contains(keyword))
    })?;
    let value = value.split_once('：').map_or(value, |(_, rest)| rest);
    let value = value.split_once(':').map_or(value, |(_, rest)| rest);
    Some(value.trim().replace("&amp;", "&"))
}

fn parse_details(document: &Html, base: &Url, manga: &mut SManga) -> Result<(), SourceError> {
    manga.title = Some(elements_text(
        document.select(&selector(".alt-nav__met-sub-link.is-current")?),
    ));
    manga.thumbnail_url = Some(
        document
            .select(&selector(".manga-detail__thumb img")?)
            .next()
            .map_or_else(String::new, |image| abs_url(base, image, "src")),
    );
    manga.description = Some(elements_text(
        document.select(&selector(".manga-detail__caption")?),
    ));
    manga.author = person_field(document, &["manga", "gambar", "漫画"]);
    manga.artist = person_field(document, &["script", "naskah", "脚本"]);
    Ok(())
}

fn parse_chapters(document: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let item_selector = selector(".manga-detail__list .manga-detail__list-item")?;
    let link_selector = selector("a")?;
    let title_selector = selector(".manga-detail__list-title")?;
    let date_selector = selector(".manga-detail__list-date")?;
    let mut chapters = Vec::new();
    for item in document.select(&item_selector) {
        let link = item.select(&link_selector).next().ok_or_else(npe)?;
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name: elements_text(item.select(&title_selector)),
            date_upload: parse_date(
                item.select(&date_selector)
                    .next()
                    .map(jsoup_text)
                    .as_deref(),
            ),
            ..SChapter::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    let parts: Vec<&str> = raw.trim().split('.').collect();
    let [first, second, third] = parts.as_slice() else {
        return 0;
    };
    let (year, month, day) = if first.len() == 4 {
        (first, second, third)
    } else {
        (third, second, first)
    };
    let (Ok(year), Ok(month), Ok(day)) = (
        year.parse::<i32>(),
        month.parse::<u32>(),
        day.parse::<u32>(),
    ) else {
        return 0;
    };
    let Some(date) = NaiveDate::from_ymd_opt(year, month, day) else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(HOST_OFFSET_SECONDS) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|time| offset.from_local_datetime(&time).single())
        .map_or(0, |local| local.with_timezone(&Utc).timestamp_millis())
}

#[async_trait]
impl Source for Holonometria {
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
        self.popular_page().await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut page = self.popular_page().await?;
        let search = query.trim();
        page.mangas.retain(|manga| {
            manga
                .title
                .as_deref()
                .is_some_and(|title| title.to_lowercase().contains(&search.to_lowercase()))
        });
        Ok(page)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        let mut details = manga;
        parse_details(&document, &base, &mut details)?;
        details.initialized = true;
        let chapters = parse_chapters(&document, &base)?;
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
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, base) = self.get_doc(&Self::chapter_url(chapter)).await?;
        let image_selector = selector(".manga-detail__swiper-wrapper img")?;
        let mut pages: Vec<Page> = document
            .select(&image_selector)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "src")),
                music_key: None,
            })
            .collect();
        pages.reverse();
        Ok(pages)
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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
    fn parses_year_first_and_year_last_dates() {
        assert_eq!(parse_date(Some("2024.11.14")), 1_731_517_200_000);
        assert_eq!(parse_date(Some("14.11.2024")), 1_731_517_200_000);
        assert_eq!(parse_date(Some("2026.4.9")), 1_775_667_600_000);
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("nope")), 0);
    }

    #[test]
    fn jsoup_text_joins_blocks_and_line_breaks_with_spaces() {
        let document = Html::parse_document("<p>A<br><br>B <span>C</span></p>");
        let paragraph = document
            .select(&selector("p").expect("selector"))
            .next()
            .expect("paragraph");
        assert_eq!(jsoup_text(paragraph), "A B C");
    }

    #[test]
    fn strips_the_domain_from_absolute_urls() {
        assert_eq!(
            strip_domain("https://holoearth.com/en/alt/holonometria/manga/vestadecooking/ep0/"),
            "/en/alt/holonometria/manga/vestadecooking/ep0/"
        );
        assert_eq!(strip_domain("/relative/path/"), "/relative/path/");
    }
}
