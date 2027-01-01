#[cfg(target_arch = "wasm32")]
mod wasm;

mod markdown;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentaidad.com";
const SOURCE_ID: i64 = 4_395_452_767_720_916_400;
const PAGE_SELECTOR: &str = "#premium-gallery a.post-gallery-item";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

static IMAGE_COUNT_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"images?$").ok());

pub struct HentaiDad {
    info: SourceInfo,
    net: Net,
}

impl HentaiDad {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "HentaiDad".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("HentaiDad ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn list_url(page: i32, segments: &[&str]) -> Result<String, SourceError> {
        let mut url =
            Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?;
            for segment in segments {
                path.push(segment);
            }
            if page > 1 {
                path.push(&page.to_string());
            }
        }
        Ok(url.to_string())
    }

    async fn get_listing(&self, url: String) -> Result<MangasPage, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let doc = Html::parse_document(&response.text());
        let card_sel = selector("article.archive-card")?;
        let kind_sel = selector(".archive-card-type")?;
        let link_sel = selector("a.archive-card-link")?;
        let mut mangas = Vec::new();
        for card in doc.select(&card_sel) {
            let is_gallery = card
                .select(&kind_sel)
                .any(|kind| whole_own_text(kind).trim() == "Gallery");
            if !is_gallery {
                continue;
            }
            if let Some(link) = card.select(&link_sel).next() {
                mangas.push(gallery_card(link, &base)?);
            }
        }
        let next_sel = selector("a.pagination-direction[rel=next]")?;
        let has_next_page = doc.select(&next_sel).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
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
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn whole_own_text(element: ElementRef<'_>) -> String {
    element
        .children()
        .filter_map(|child| match child.value() {
            scraper::Node::Text(text) => Some(text.text.as_ref()),
            scraper::Node::Document
            | scraper::Node::Fragment
            | scraper::Node::Doctype(_)
            | scraper::Node::Comment(_)
            | scraper::Node::Element(_)
            | scraper::Node::ProcessingInstruction(_) => None,
        })
        .collect::<String>()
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

fn parse_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|value| DateTime::parse_from_rfc3339(value.trim()).ok())
        .map_or(0, |value| value.timestamp_millis())
}

fn gallery_card(link: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let title_sel = selector(".archive-card-title")?;
    let image_sel = selector("img")?;
    let title = link
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
    Ok(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(jsoup_text(title)),
        thumbnail_url: link
            .select(&image_sel)
            .next()
            .map(|image| abs_url(base, image, "src")),
        ..SManga::default()
    })
}

fn image_count(header: ElementRef<'_>) -> Result<Option<String>, SourceError> {
    let span_sel = selector(".post-meta span")?;
    let Some(re) = IMAGE_COUNT_RE.as_ref() else {
        return Ok(None);
    };
    Ok(header
        .select(&span_sel)
        .find(|span| re.is_match(whole_own_text(*span).trim()))
        .map(jsoup_text))
}

fn parse_details(doc: &Html, base: &Url, manga_url: &str) -> Result<SManga, SourceError> {
    let header_sel = selector("header.post-header")?;
    let header = doc
        .select(&header_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing post header".to_owned()))?;
    let h1_sel = selector("h1")?;
    let title = header
        .select(&h1_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let exclusive_sel = selector(".post-exclusive")?;
    let tag_sel = selector(".post-tags a")?;
    let description_sel = selector(".post-description > div")?;
    let page_sel = selector(PAGE_SELECTOR)?;
    let og_sel = selector(r#"meta[property="og:image"]"#)?;
    let img_sel = selector("img")?;
    let thumbnail_url = doc
        .select(&page_sel)
        .find_map(|item| item.select(&img_sel).next())
        .map(|image| abs_url(base, image, "src"))
        .or_else(|| {
            doc.select(&og_sel)
                .next()
                .and_then(|meta| meta.attr("content").map(str::to_owned))
        });
    let genres: Vec<String> = doc.select(&tag_sel).map(jsoup_text).collect();
    let genre = (!genres.is_empty()).then(|| genres.join(", "));
    let facts = vec![
        header.select(&exclusive_sel).next().map(jsoup_text),
        image_count(header)?,
    ];
    let mut builder = MarkdownDescription::default();
    builder.info(&facts);
    builder.description_html(doc.select(&description_sel).next(), base);
    Ok(SManga {
        url: manga_url.to_owned(),
        title: Some(jsoup_text(title)),
        thumbnail_url,
        genre,
        description: builder.build(),
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapter_time(doc: &Html) -> i64 {
    let time_sel = Selector::parse(".post-meta time").ok();
    time_sel
        .and_then(|sel| {
            doc.select(&sel)
                .next()
                .and_then(|time| time.attr("datetime").map(str::to_owned))
        })
        .map_or(0, |value| parse_instant(Some(&value)))
}

#[async_trait]
impl Source for HentaiDad {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: FILTER_HINT.to_owned(),
        }])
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
        self.get_listing(Self::list_url(page, &["trending"])?).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_listing(Self::list_url(page, &["images"])?).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Self::list_url(page, &["search"])?;
        if !query.trim().is_empty() {
            let mut parsed =
                Url::parse(&url).map_err(|error| SourceError::Other(error.to_string()))?;
            parsed.query_pairs_mut().append_pair("q", query.trim());
            url = parsed.to_string();
        }
        self.get_listing(url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", manga.url)))
            .await?
            .success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let doc = Html::parse_document(&response.text());
        let page_sel = selector(PAGE_SELECTOR)?;
        let chapters = if doc.select(&page_sel).next().is_none() {
            Vec::new()
        } else {
            vec![SChapter {
                url: manga.url.clone(),
                name: "Gallery".to_owned(),
                date_upload: parse_chapter_time(&doc),
                ..SChapter::default()
            }]
        };
        let details = parse_details(&doc, &base, &manga.url)?;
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
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        let doc = Html::parse_document(&response.text());
        let link_sel = selector(PAGE_SELECTOR)?;
        Ok(doc
            .select(&link_sel)
            .enumerate()
            .map(|(index, link)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, link, "href")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or(SourceError::Unsupported)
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
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
    fn builds_listing_urls_with_the_page_as_a_path_segment() {
        assert_eq!(
            HentaiDad::list_url(1, &["trending"]).unwrap(),
            "https://hentaidad.com/trending"
        );
        assert_eq!(
            HentaiDad::list_url(2, &["trending"]).unwrap(),
            "https://hentaidad.com/trending/2"
        );
        assert_eq!(
            HentaiDad::list_url(2, &["search"]).unwrap(),
            "https://hentaidad.com/search/2"
        );
    }

    #[test]
    fn parses_instant_dates() {
        assert_eq!(
            parse_instant(Some("2026-12-05T11:01:01+01:00")),
            1_796_464_861_000
        );
        assert_eq!(
            parse_instant(Some("2026-12-05T10:01:01Z")),
            1_796_464_861_000
        );
        assert_eq!(parse_instant(Some("nope")), 0);
        assert_eq!(parse_instant(None), 0);
    }
}
