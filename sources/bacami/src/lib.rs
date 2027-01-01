mod filters;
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
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://v1.bacami.site";
const SOURCE_ID: i64 = 2_677_079_941_490_683_989;
const DATE_FORMAT_HINT: &str = "%d %B, %Y";
const JAKARTA_OFFSET_SECONDS: i32 = 7 * 60 * 60;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

pub struct Bacami {
    info: SourceInfo,
    net: Net,
}

impl Bacami {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Bacami".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Bacami ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((Html::parse_document(&response.text()), base))
    }

    fn list_url(segments: &[&str], page: i32) -> Result<String, SourceError> {
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?;
            for segment in segments {
                path.push(segment);
            }
            if page > 1 {
                path.push("page");
                path.push(&page.to_string());
            }
        }
        Ok(url.into())
    }

    async fn parse_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&url).await?;
        manga_list(&doc, &base)
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        if segments.iter().all(|segment| segment.is_empty()) {
            return Ok(None);
        }
        let manga_path = if segments.first().copied() == Some("komik") {
            url.path().to_owned()
        } else {
            let (doc, page_base) = self.get_doc(url.as_str()).await?;
            let link_sel = selector(
                "div.allc a[href*='/komik/'], a.midall[href*='/komik/'], .breadcrumb a[href*='/komik/']",
            )?;
            let Some(href) = doc
                .select(&link_sel)
                .next()
                .map(|element| abs_url(&page_base, element, "href"))
            else {
                return Ok(None);
            };
            Url::parse(&href)
                .map_err(|error| SourceError::Other(format!("invalid url {href}: {error}")))?
                .path()
                .to_owned()
        };
        let (doc, _) = self.get_doc(&format!("{BASE_URL}{manga_path}")).await?;
        let mut details = parse_details(&doc)?;
        details.url = manga_path;
        details.initialized = true;
        Ok(Some(details))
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

fn manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_sel = selector("article.genre-card")?;
    let title_sel = selector("div.genre-info > a")?;
    let cover_sel = selector("div.genre-cover > a")?;
    let img_sel = selector("div.genre-cover > a > img")?;
    let mut mangas = Vec::new();
    for element in doc.select(&card_sel) {
        let title = element
            .select(&title_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
        let url = element
            .select(&cover_sel)
            .next()
            .map(|link| abs_url(base, link, "href"))
            .ok_or_else(|| SourceError::Other("missing card link".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&url),
            title: Some(title),
            thumbnail_url: element.select(&img_sel).next().map(img_attr),
            ..SManga::default()
        });
    }
    let next_sel = selector("div.paginate a.next.page-numbers")?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

fn parse_details(doc: &Html) -> Result<SManga, SourceError> {
    let content_sel = selector("#komik > section.manga-content")?;
    let Some(content) = doc.select(&content_sel).next() else {
        return Ok(SManga::default());
    };
    let title = content
        .select(&selector("header > h1")?)
        .next()
        .map_or_default(jsoup_text);
    let title = title
        .strip_suffix("Bahasa Indonesia")
        .map_or(title.as_str(), str::trim)
        .to_owned();
    let thumbnail_url = content
        .select(&selector("figure .image-wrap img")?)
        .next()
        .map(img_attr);
    let author = content
        .select(&selector(".info-item")?)
        .find(|item| jsoup_text(*item).to_lowercase().contains("author"))
        .and_then(|item| item.select(&selector(".info-value").ok()?).next())
        .map(jsoup_text)
        .or_else(|| {
            content
                .select(&selector("div > div > div:nth-child(3) > span.info-value").ok()?)
                .next()
                .map(jsoup_text)
        });
    let genre_sel = selector("nav > span > a")?;
    let genre: Vec<String> = content.select(&genre_sel).map(jsoup_text).collect();
    let alt_title: String = content
        .select(&selector("p.manga-altname")?)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(" ");
    let description: String = content
        .select(&selector("p.manga-description")?)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(" ");
    let description = if alt_title.is_empty() {
        description
    } else if description.is_empty() {
        format!("Alternative Title: {alt_title}")
    } else {
        format!("{description}\n\nAlternative Title: {alt_title}")
    };
    Ok(SManga {
        title: Some(title),
        thumbnail_url,
        author,
        genre: (!genre.is_empty()).then(|| genre.join(", ")),
        genres: genre,
        alt_titles: vec![alt_title],
        description: Some(description),
        status: parse_status(doc)?,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_status(doc: &Html) -> Result<i32, SourceError> {
    let ongoing_sel = selector(".hot-tag, .project-tag")?;
    if doc.select(&ongoing_sel).next().is_some() {
        return Ok(STATUS_ONGOING);
    }
    let completed_sel = selector(".tamat-tag")?;
    if doc.select(&completed_sel).next().is_some() {
        return Ok(STATUS_COMPLETED);
    }
    Ok(STATUS_UNKNOWN)
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = selector("ol.chapter-list > li")?;
    let link_sel = selector("a.ch-link")?;
    let date_sel = selector("span.ch-date")?;
    let mut chapters = Vec::new();
    for element in doc.select(&item_sel) {
        let Some(link) = element.select(&link_sel).next() else {
            continue;
        };
        let raw_name = jsoup_text(link);
        let name = substring_after(&raw_name, "–");
        let name = substring_after(&name, "-").trim().to_owned();
        let name = if name.is_empty() { raw_name } else { name };
        let chapter_number = chapter_number(&name);
        let date: String = element.select(&date_sel).map(jsoup_text).collect();
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name,
            number: Some(ext_common::metadata::chapter_number_string(
                if chapter_number < 0.0 {
                    f64::NAN
                } else {
                    chapter_number
                },
            )),
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "The legacy chapter number is f32"
            )]
            chapter_number: chapter_number as f32,
            date_upload: parse_date(&date),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn chapter_number(name: &str) -> f64 {
    let Ok(regex) = Regex::new(r"(?i)(?:Chapter|Ch\.)\s+([0-9]+(?:\.[0-9]+)?)") else {
        return -1.0;
    };
    regex
        .captures(name)
        .and_then(|captures| captures.get(1))
        .and_then(|matched| matched.as_str().parse::<f64>().ok())
        .unwrap_or(-1.0)
}

fn parse_date(raw: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(raw.trim(), DATE_FORMAT_HINT) else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(JAKARTA_OFFSET_SECONDS) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|time| offset.from_local_datetime(&time).single())
        .map_or(0, |local| local.with_timezone(&Utc).timestamp_millis())
}

fn image_urls(script: &str) -> Vec<String> {
    let Some(start) = script.find("imageUrls:") else {
        return Vec::new();
    };
    let rest = &script[start + "imageUrls:".len()..];
    let end = rest.find("],").map_or(rest.len(), |index| index + 1);
    let raw = &rest[..end];
    serde_json::from_str::<Vec<String>>(raw).unwrap_or_default()
}

#[async_trait]
impl Source for Bacami {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::build())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::list_url(&["custom-search", "orderby", "score"], page)?;
        self.parse_list(url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::list_url(&["custom-search", "orderby", "latest"], page)?;
        self.parse_list(url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = web_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        if !query.trim().is_empty() {
            let url = Self::list_url(&["search", query], page)?;
            return self.parse_list(url).await;
        }
        let state = filters::state(filters);
        let mut segments: Vec<&str> = if state.new_komik {
            vec!["komik-baru"]
        } else {
            vec!["custom-search"]
        };
        if !state.new_komik {
            for (prefix, value) in [
                ("genre", state.genre.as_str()),
                ("status", state.status.as_str()),
                ("type", state.kind.as_str()),
                ("orderby", state.order_by.as_str()),
            ] {
                if value != "all" && !(prefix == "orderby" && value == "latest") {
                    segments.push(prefix);
                    segments.push(value);
                }
            }
        }
        let url = Self::list_url(&segments, page)?;
        self.parse_list(url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        let mut details = parse_details(&doc)?;
        details.url.clone_from(&manga.url);
        if details.title.as_deref().is_none_or(str::is_empty) {
            details.title.clone_from(&manga.title);
        }
        details.initialized = true;
        let chapters = parse_chapters(&doc, &base)?;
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
        let doc = Html::parse_document(&response.text());
        let script_sel = selector("script")?;
        let script = doc.select(&script_sel).find_map(|element| {
            let data: String = element.text().collect();
            data.to_lowercase().contains("imageurls").then_some(data)
        });
        let Some(script) = script else {
            return Ok(Vec::new());
        };
        Ok(image_urls(&script)
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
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

fn web_url(query: &str) -> Option<Url> {
    Url::parse(query.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

fn substring_after(value: &str, delimiter: &str) -> String {
    match value.find(delimiter) {
        Some(index) => value[index + delimiter.len()..].to_owned(),
        None => value.to_owned(),
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn img_attr(element: ElementRef<'_>) -> String {
    let data_src = element.attr("data-src").map_or_default(str::trim);
    if data_src.is_empty() {
        element.attr("src").map_or_default(str::trim).to_owned()
    } else {
        data_src.to_owned()
    }
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    let Some(value) = element
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return String::new();
    };
    if value.starts_with("//") {
        return format!("{}:{value}", base.scheme());
    }
    if let Some((scheme, rest)) = value.split_once("://")
        && matches!(scheme, "http" | "https")
        && !rest.is_empty()
    {
        return value.to_owned();
    }
    if value.starts_with('/') {
        return format!("{}{value}", base.origin().ascii_serialization());
    }
    base.join(value).map_or_default(Into::into)
}

fn strip_domain(raw_url: &str) -> String {
    let decoded = percent_encoding::percent_decode_str(raw_url).decode_utf8_lossy();
    if let Some((scheme, rest)) = decoded.split_once("://")
        && matches!(scheme, "http" | "https")
    {
        return rest
            .find('/')
            .map_or_else(String::new, |index| rest[index..].to_owned());
    }
    decoded.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_chapter_date_in_jakarta_time() {
        assert_eq!(parse_date("3 December, 2026"), 1_796_230_800_000);
        assert_eq!(parse_date("27 November, 2026"), 1_795_712_400_000);
        assert_eq!(parse_date(""), 0);
        assert_eq!(parse_date("3 de diciembre, 2026"), 0);
    }

    #[test]
    fn reads_the_chapter_number_from_the_name() {
        assert!((chapter_number("Chapter 1201") - 1201.0).abs() < f64::EPSILON);
        assert!((chapter_number("ch. 12.5") - 12.5).abs() < f64::EPSILON);
        assert!((chapter_number("Chapter 1201 - Lanjut") - 1201.0).abs() < f64::EPSILON);
        assert!((chapter_number("Prolog") + 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn splits_the_chapter_name_after_the_dash() {
        assert_eq!(
            substring_after("One Piece – Chapter 1201", "–").trim(),
            "Chapter 1201"
        );
        assert_eq!(substring_after("Chapter 42", "-"), "Chapter 42");
    }

    #[test]
    fn reads_the_paged_urls() {
        assert_eq!(
            Bacami::list_url(&["custom-search", "orderby", "score"], 1)
                .ok()
                .as_deref(),
            Some("https://v1.bacami.site/custom-search/orderby/score")
        );
        assert_eq!(
            Bacami::list_url(&["custom-search", "orderby", "score"], 2)
                .ok()
                .as_deref(),
            Some("https://v1.bacami.site/custom-search/orderby/score/page/2")
        );
        assert_eq!(
            Bacami::list_url(&["search", "love"], 2).ok().as_deref(),
            Some("https://v1.bacami.site/search/love/page/2")
        );
    }

    #[test]
    fn extracts_the_image_urls_from_the_script() {
        let script = r#"imageUrls: ["https:\/\/a.example\/1.jpg","https:\/\/a.example\/2.jpg"],"#;
        assert_eq!(
            image_urls(script),
            vec![
                "https://a.example/1.jpg".to_owned(),
                "https://a.example/2.jpg".to_owned()
            ]
        );
        assert_eq!(image_urls("nothing"), Vec::<String>::new());
    }
}
