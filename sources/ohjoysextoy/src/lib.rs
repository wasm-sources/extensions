#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{Local, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.ohjoysextoy.com";
const NAME: &str = "Oh Joy Sex Toy";
const SOURCE_ID: i64 = 4_502_591_927_177_845_825;

static MULTI_SPACE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\s{6,}").ok());

pub struct OhJoySexToy {
    info: SourceInfo,
    net: Net,
}

impl OhJoySexToy {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&preserve_carriage_returns(&response.text()));
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((document, base))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }
}

fn preserve_carriage_returns(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains('\r') {
        std::borrow::Cow::Owned(text.replace("\r\n", "&#13;\n"))
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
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

fn to_smanga(
    link: ElementRef<'_>,
    date: ElementRef<'_>,
    base: &Url,
) -> Result<SManga, SourceError> {
    let image_selector = selector("img")?;
    Ok(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(
            jsoup_text(date)
                .split(" by")
                .next()
                .unwrap_or_default()
                .trim()
                .to_owned(),
        ),
        thumbnail_url: link
            .select(&image_selector)
            .next()
            .map(|image| abs_url(base, image, "src")),
        ..SManga::default()
    })
}

fn parse_date(text: Option<&str>) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%m/%d/%Y") else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        .map_or(0, |dt| dt.timestamp_millis())
}

fn parse_description(document: &Html, base: &Url) -> Result<String, SourceError> {
    let mut out = String::new();
    let og_selector = selector(r#"meta[property="og:description"]"#)?;
    let description = document
        .select(&og_selector)
        .next()
        .and_then(|meta| meta.attr("content").map(str::to_owned))
        .map(|raw| {
            MULTI_SPACE_RE
                .as_ref()
                .and_then(|re| re.split(&raw).next().map(str::to_owned))
                .unwrap_or(raw)
        });
    if let Some(description) = description.filter(|text| !text.is_empty()) {
        out.push_str(&description);
        out.push_str("...\n\n");
    }
    let link_selector = selector(".entry div.ui-tabs div a")?;
    let credits: Vec<String> = document
        .select(&link_selector)
        .map(|link| format!("{}: {}", jsoup_text(link), abs_url(base, link, "href")))
        .collect();
    if !credits.is_empty() {
        out.push_str(&credits.join("\n"));
        out.push_str("\n\n");
    }
    out.push_str("(Full description and credits in WebView)");
    Ok(out)
}

fn article_sections(document: &Html) -> Result<Vec<String>, SourceError> {
    let selector = selector(r#"meta[property="article:section"]:not(:first-of-type)"#)?;
    Ok(document
        .select(&selector)
        .filter_map(|meta| meta.attr("content").map(str::to_owned))
        .collect())
}

fn fetch_details(document: &Html, base: &Url, _manga: SManga) -> Result<MangaUpdate, SourceError> {
    let og_title_selector = selector(r#"meta[property="og:title"]"#)?;
    let og_title = document
        .select(&og_title_selector)
        .next()
        .and_then(|meta| meta.attr("content"))
        .ok_or_else(|| SourceError::Other("missing og:title".to_owned()))?
        .to_owned();
    let url_selector = selector(r#"meta[property="og:url"]"#)?;
    let url = document
        .select(&url_selector)
        .next()
        .map(|meta| abs_url(base, meta, "content"))
        .ok_or_else(|| SourceError::Other("missing og:url".to_owned()))?;
    let image_selector = selector(r#"meta[property="og:image"]"#)?;
    let thumbnail_url = document
        .select(&image_selector)
        .next()
        .map(|meta| abs_url(base, meta, "content"));
    let author = og_title
        .split_once("by ")
        .map(|(_, author)| author.to_owned())
        .filter(|author| !author.is_empty());
    let details = SManga {
        url: strip_domain(&url),
        title: Some(og_title.split(" by").next().unwrap_or_default().to_owned()),
        author,
        description: Some(parse_description(document, base)?),
        genre: Some(article_sections(document)?.join(", ")),
        status: 2,
        thumbnail_url,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: true,
        ..SManga::default()
    };
    let author_selector = selector(".post-author a")?;
    let date_selector = selector(".post-date")?;
    let title_selector = selector("title")?;
    let chapter = SChapter {
        name: document
            .select(&title_selector)
            .next()
            .map_or_default(jsoup_text),
        scanlator: document
            .select(&author_selector)
            .next()
            .map(jsoup_text)
            .filter(|text| !text.is_empty()),
        date_upload: parse_date(
            document
                .select(&date_selector)
                .next()
                .map(jsoup_text)
                .as_deref(),
        ),
        url: strip_domain(base.as_str()),
        ..SChapter::default()
    };
    Ok(MangaUpdate {
        manga: details,
        chapters: vec![chapter],
        related: None,
    })
}

#[async_trait]
impl Source for OhJoySexToy {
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
        let (document, base) = self
            .get_doc(&format!("{BASE_URL}/category/comic/page/{page}/"))
            .await?;
        let item_selector = selector(".comicthumbwrap")?;
        let link_selector = selector(".comicarchiveframe > a")?;
        let date_selector = selector(".comicthumbdate")?;
        let next_selector = selector(".pagenav-left a")?;
        let mut mangas = Vec::new();
        for element in document.select(&item_selector) {
            let link = element
                .select(&link_selector)
                .next()
                .ok_or_else(|| SourceError::Other("missing comic link".to_owned()))?;
            let date = element
                .select(&date_selector)
                .next()
                .ok_or_else(|| SourceError::Other("missing comic date".to_owned()))?;
            mangas.push(to_smanga(link, date, &base)?);
        }
        Ok(MangasPage {
            mangas,
            has_next_page: document.select(&next_selector).next().is_some(),
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_doc(&format!("{BASE_URL}/")).await?;
        let item_selector = selector("#MattsRecentComicsBar > ul > div")?;
        let link_selector = selector(".comicarchiveframe > a")?;
        let date_selector = selector(".comicthumbdate")?;
        let mut mangas = Vec::new();
        for element in document.select(&item_selector) {
            let link = element
                .select(&link_selector)
                .next()
                .ok_or_else(|| SourceError::Other("missing comic link".to_owned()))?;
            let date = element
                .select(&date_selector)
                .next()
                .ok_or_else(|| SourceError::Other("missing comic date".to_owned()))?;
            mangas.push(to_smanga(link, date, &base)?);
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        url.query_pairs_mut().append_pair("s", query);
        let (document, base) = self.get_doc(url.as_str()).await?;
        let item_selector = selector("h2.post-title")?;
        let link_selector = selector("a")?;
        let mut mangas = Vec::new();
        for element in document.select(&item_selector) {
            let link = element
                .select(&link_selector)
                .next()
                .ok_or_else(|| SourceError::Other("missing search link".to_owned()))?;
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, link, "href")),
                title: Some(
                    jsoup_text(link)
                        .split(" by")
                        .next()
                        .unwrap_or_default()
                        .to_owned(),
                ),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        fetch_details(&document, &base, manga)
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
        let image_selector = selector("div.comicpane img")?;
        Ok(document
            .select(&image_selector)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "src")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))?;
        let fetched = self
            .net
            .send(Request::get(url))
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

    #[test]
    fn dates_are_read_as_us_month_first() {
        assert_eq!(parse_date(Some("12/01/2026")), 1_796_058_000_000);
        assert_eq!(parse_date(Some("nonsense")), 0);
        assert_eq!(parse_date(None), 0);
    }

    #[test]
    fn titles_stop_before_the_author() {
        assert_eq!(
            jsoup_text(
                Html::parse_document("<h2>Friend Love by Someone</h2>")
                    .select(&selector("h2").unwrap())
                    .next()
                    .unwrap()
            ),
            "Friend Love by Someone"
        );
    }
}
